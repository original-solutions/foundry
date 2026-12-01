// Wire types, matching the serde JSON of foundry-proto, and the calls the UI makes.

export type SessionState = "starting" | "working" | "waiting_for_you" | "idle" | "finished" | "failed" | "stuck" | "unreachable";
export type TerminalState = "running" | "exited" | "unreachable";

export interface Rec<T> {
  owner: string;
  version: number;
  deleted: boolean;
  body: T;
}

export interface Workspace {
  id: string;
  project: string;
  name: string;
  branch: string;
  base: string;
}
export interface Terminal {
  id: string;
  workspace: string;
  state: TerminalState;
  exit_code: number | null;
}
export interface Session {
  id: string;
  workspace: string;
  terminal: string;
  model: string;
  state: SessionState;
  /** The name a person gave it, shown in place of its first prompt. Absent from an older daemon's record. */
  name?: string | null;
}
export interface MachineSample {
  load_per_core: number;
  free_memory: number;
  free_disk: number;
  sessions: number;
  /** The tag the machine's updater refused after rolling it back. Absent from an older daemon's sample. */
  update_refused?: string | null;
  /** The version the machine's daemon runs, like `0.9.0`. Absent from an older daemon's sample. */
  version?: string | null;
  /** The release waiting on the machine to be installed, like `v0.9.1`. Absent from an older daemon's sample. */
  update_ready?: string | null;
}

export type AnyRecord =
  | ({ kind: "workspace" } & Rec<Workspace>)
  | ({ kind: "terminal" } & Rec<Terminal>)
  | ({ kind: "session" } & Rec<Session>)
  | ({ kind: "machine_sample" } & Rec<MachineSample>);

export interface SharedSettings {
  seq: number;
  machines: { id: string; name: string; address: string }[];
  priority: string[];
  projects: Project[];
  limits: Record<string, Limits>;
  /** The fleet's factory settings. The UI reads them from GET /api/factory; the socket's copy is declared only to keep the wire type whole. */
  factory?: FactorySettings;
  /** Each project's factory setting by project id; a project not listed has its factory off. */
  project_factory?: Record<string, ProjectFactory>;
  /** The fleet settings of each host, by host kind. Absent from an older daemon; an unset host holds its defaults. */
  host?: { vims?: VimsHost };
  /** Each project's host setting by project id. Its fields may be absent: absent reads as off, not paused and blank. */
  project_host?: Record<string, ProjectHost>;
  /** The fleet's scheduled tasks by id. Absent when there are none, and from an older daemon. */
  schedules?: Record<string, Schedule>;
}
/** The `host:vims` fleet settings: the repo owners whose projects may run on Vims, the login Vims runs act as, and the vCPU the lease holder counts against. */
export interface VimsHost {
  kind: "vims";
  owners: string[];
  login: string;
  vcpu_limit: number;
}
/** One project's host setting (`host:<project>`) as the settings carry it. */
export interface ProjectHost {
  kind: "vims";
  on?: boolean;
  paused?: boolean;
  /** The login written at turn-on from `host:vims.login`. */
  login?: string;
  template?: string;
  gate_template?: string;
}
/** What placement keeps a machine under. `min_free_disk` is bytes. */
export interface Limits {
  max_sessions: number;
  max_load_per_core: number;
  min_free_disk: number;
}
export interface Project {
  id: string;
  name: string;
  repo: string;
}

/** Whether each of a machine's gateway keys is set. Never a value. */
export interface GatewayKeys {
  key: boolean;
  management: boolean;
}
/** What a machine reports it keeps in its own secret store: the GitHub logins it holds, the skill and the gateway key flags. */
export interface MachineHeld {
  logins: string[];
  skill: boolean;
  /** The machine's default GitHub login. Missing or null from a peer built before it was reported. */
  default?: string | null;
  /** Missing or null from a peer built before it was reported. */
  gateway?: GatewayKeys | null;
  /** Whether the Vims token is set. Missing or null from a peer built before it was reported. */
  vims?: boolean | null;
}

/** What a machine takes from a peer, as the daemon works it out from the protocol its link speaks. */
export interface Capabilities {
  /** It takes secrets and a default login from a peer. */
  machine_settings: boolean;
  /** It knows hosts' fleet settings and tokens. */
  hosts: boolean;
}

export type UiMessage =
  | {
      type: "state";
      protocol: number;
      records: AnyRecord[];
      settings: SharedSettings;
      online?: string[];
      /** What each machine holds, by machine id. */
      held?: Record<string, MachineHeld>;
      /** The protocol each open link speaks, by machine id; this machine's own is the daemon's. */
      protocols?: Record<string, number>;
      /** Each machine's status, by machine id; missing from a daemon built before it sent them. */
      status?: Record<string, MachineStatus>;
      /** The machine that holds the coordinator role; missing from a daemon built before it said. */
      acting?: string;
      /** What each machine in `protocols` takes from a peer, by machine id. Absent from a daemon that predates it. */
      capabilities?: Record<string, Capabilities>;
    }
  | { type: "held"; protocol: number; machine: string; held: MachineHeld }
  | { type: "record"; protocol: number; record: AnyRecord }
  | { type: "settings"; protocol: number; settings: SharedSettings; acting?: string }
  | { type: "factory_status"; protocol: number; status: FactoryStatus };

/** Whether the daemon serving the page hears a machine. */
export type MachineStatus = "online" | "offline" | "unknown";

/** The fleet's factory settings. */
export interface FactorySettings {
  paused: boolean;
  poll_seconds: number;
  feedback_seconds: number;
  max_runs: number;
  max_gates: number;
  model: string;
  effort: string;
}
/** How much of the fleet a project's runs may take beside the others': High weighs 4, Normal 2, Low 1. */
export type Priority = "high" | "normal" | "low";
/** One project's factory setting: on or off, the GitHub logins it acts as in order (`login` is the first, as the daemon sends it), whether its claims are paused, and its priority. */
export interface ProjectFactory {
  on: boolean;
  logins: string[];
  login: string;
  paused: boolean;
  priority: Priority;
}
/** Why a coordinator that does not hold a project's lease is idle. */
export type NotHolding = { kind: "no_token"; login: string } | { kind: "held_by"; machine: string; generation: number };
/** An issue that waits, and why. `run` names the run a feedback round belongs to. */
export interface FactoryWaiting {
  issue: number;
  title: string;
  reason: string;
  run?: string | null;
  /** Its run's parts; missing from a daemon built before it sent them. */
  parts?: RunParts;
}
/** A run id's parts, as the daemon sends them beside the id: `owner` and `repo` lowercase. */
export interface RunParts {
  owner: string;
  repo: string;
  issue: number;
  attempt: number;
}
/** A run being built. */
export interface LiveRun {
  run: string;
  /** Its run's parts; missing from a daemon built before it sent them. */
  parts?: RunParts;
  title: string;
  step: string;
  machine: string;
  gate_retries_used: number;
  minutes_used: number;
  workspaces: string[];
  sessions: string[];
  /** Whether the run holds one of the fleet's run slots. Absent from an older daemon: read as false. */
  holds_slot?: boolean;
  /** Whether a gate of the run is running, which holds one of the fleet's gate slots. Absent from an older daemon: read as false. */
  holds_gate?: boolean;
  /** Whether a newer session is owed or on its way, so the listed session is the old one. Absent from an older daemon: read as false. */
  relaunching?: boolean;
  /** Where a run on a host other than the fleet is: absent for a fleet run, whose `machine` is where it builds. For a Vims run `machine` is the lease holder. */
  host?: RunHost | null;
  /** Whether a `building` run's pull request waits on its gate or its required checks. Absent from an older daemon, and when false. */
  gating?: boolean;
  /** The pull request its session reported, once it has. Absent from an older daemon. */
  pr_url?: string | null;
}
/** A run on Vims: its workspace there, whether Vims could not be reached, and what the run waits on. */
export interface RunHost {
  kind: "vims";
  workspace: string;
  unreachable: boolean;
  waits_on?: string | null;
}
/** A run that stopped and waits for a person. */
export interface HeldUp {
  run: string;
  /** Its run's parts; missing from a daemon built before it sent them. */
  parts?: RunParts;
  kind: "stuck" | "needs_info";
  reason: string;
  /** The run's current workspaces. Missing in a status from a peer built before held-up runs named them. */
  workspaces?: string[];
  /** The pull request it reported, if it got that far. */
  pr_url?: string | null;
}
/** A run that ended. */
export interface FinishedRun {
  run: string;
  /** Its run's parts; missing from a daemon built before it sent them. */
  parts?: RunParts;
  title: string;
  outcome: "pr-open" | "stuck" | "needs-info";
  pr_end: "merged" | "closed" | null;
  pr_url: string | null;
}
/** An issue another factory claimed. */
export interface ForeignClaim {
  issue: number;
  title: string;
  state: string;
}
/** The GitHub credential a factory pass acts with: the org's App by its slug, or a login. */
export type ActingAs = ({ kind: "app"; slug: string } | { kind: "login"; login: string }) & {
  /** The credential in words, as `foundryd status` prints it; missing from a daemon built before it sent them. */
  text?: string;
};

/** What a project's lease holder last said about its factory. */
export interface FactoryStatus {
  project: string;
  pass: number;
  holds: boolean;
  generation: number;
  not_holding: NotHolding | null;
  idle: string | null;
  owner_ignored: boolean;
  ready: FactoryWaiting[];
  feedback_waiting: FactoryWaiting[];
  runs: LiveRun[];
  held_up: HeldUp[];
  gate_infra: string[];
  finished: FinishedRun[];
  foreign: ForeignClaim[];
  /** The GitHub credential the writer's newest pass acted with; absent in a status from an older daemon. */
  credential?: ActingAs | null;
  /** The workspaces of the project still to be removed from a host. Absent from an older daemon. */
  to_remove?: ToRemove[];
}
/** A workspace on a host that is still to be removed. */
export interface ToRemove {
  kind: "vims";
  run: string;
  name: string;
}
/** What `GET /api/factory` answers: the settings, and each project with the status believed of it. */
export interface FactoryOverview {
  settings: FactorySettings;
  projects: { id: string; name: string; factory: ProjectFactory; writer: string | null; status: FactoryStatus | null }[];
}

/** What holds an archive up. */
export interface Blockers {
  uncommitted: string[];
  unpushed: string[];
  submodules: string[];
  /** Its folder is no longer a git worktree of its project, so what is in it could not be checked. */
  detached: boolean;
  /** The factory sessions that still run in it, which archiving anyway ends. Empty from an owner that does not name them. */
  factorySessions: string[];
}

/**
 * What a daemon that predates the `unreadable` flag puts in place of each string of an answer it
 * could not read the secret store for (`secrets::HIDDEN_UNREADABLE`). Read only from an answer
 * that carries no `unreadable` flag; never a value to show or send back.
 */
export const HIDDEN_BEFORE_FLAG = "[hidden: the secret store could not be read]";

/** Whether any string in `value`, at any depth, is the text of a daemon that predates the `unreadable` flag. */
function holdsPreFlagText(value: unknown): boolean {
  if (typeof value === "string") return value === HIDDEN_BEFORE_FLAG;
  if (Array.isArray(value)) return value.some(holdsPreFlagText);
  if (value !== null && typeof value === "object") return Object.values(value).some(holdsPreFlagText);
  return false;
}

/**
 * Whether the daemon answered a write with its strings given as unreadable (its secret store
 * could not be read after the write was made): its `unreadable` flag when it sends one, else
 * whether any string of the answer is the text a daemon that predates the flag put in their place.
 */
export function unreadable(answer: Record<string, unknown>): boolean {
  return typeof answer.unreadable === "boolean" ? answer.unreadable : holdsPreFlagText(answer);
}

/** A request the daemon refused, with the text it gave. */
export class ApiError extends Error {
  /** The HTTP status the daemon answered with, when it answered. */
  readonly status?: number;
  /** The kind of refusal, where the daemon names one for a client to act on. */
  readonly reason?: string;
  /** The key of the field of the edited setting the refusal names, where the daemon names one: the page places the refusal beside that field. */
  readonly field?: string;
  constructor(message: string, status?: number, reason?: string, field?: string) {
    super(message);
    this.status = status;
    this.reason = reason;
    this.field = field;
  }
}

/**
 * Whether `error` is the daemon saying git could not fetch the project's repo (`reason:
 * "git_fetch"`): its address or this machine's access to it, which no task can fix.
 */
export function cannotFetch(error: unknown): boolean {
  return error instanceof ApiError && error.reason === "git_fetch";
}

/** Posts `body` as JSON to `path` and gives back the status and JSON body; `signal`, when given, aborts the request and the read of its body. */
export async function post(path: string, body?: unknown, { signal }: { signal?: AbortSignal } = {}): Promise<{ status: number; json: Record<string, unknown> }> {
  const response = await fetch(path, {
    method: "POST",
    headers: body === undefined ? undefined : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal,
  });
  return answered(response);
}

/**
 * A response's status and JSON body; `{}` for a body that is empty, not JSON, or breaks off, since
 * the status has already arrived. A body whose request is aborted fails the call with the abort.
 */
async function answered(response: Response): Promise<{ status: number; json: Record<string, unknown> }> {
  let json: Record<string, unknown> = {};
  let text = "";
  try {
    text = await response.text();
  } catch (error) {
    // fetch fails a body that breaks off with a TypeError, and one whose signal aborts with the signal's reason.
    if (!(error instanceof TypeError)) throw error;
  }
  try {
    const parsed: unknown = JSON.parse(text);
    if (parsed && typeof parsed === "object") json = parsed as Record<string, unknown>;
  } catch {
    // An empty or non-JSON body, as a 204 has.
  }
  return { status: response.status, json };
}

export function refused(status: number, json: Record<string, unknown>): ApiError {
  return new ApiError(typeof json.error === "string" ? json.error : `request failed (${status})`, status, typeof json.reason === "string" ? json.reason : undefined, typeof json.field === "string" ? json.field : undefined);
}

/** Reads `path`: its JSON body, or the daemon's refusal as an `ApiError` with its status. */
export async function get(path: string): Promise<Record<string, unknown>> {
  const response = await fetch(path);
  let json: Record<string, unknown> = {};
  try {
    json = (await response.json()) as Record<string, unknown>;
  } catch {
    // Not JSON: the status says what went wrong.
  }
  if (!response.ok) throw refused(response.status, json);
  return json;
}

/** A machine in the machine list, and whether this machine's daemon hears from it. */
export interface MachineChoice {
  id: string;
  name: string;
  online: boolean;
}

/** The machine list, with which one is this machine. */
export async function listMachines(): Promise<{ me: string; machines: MachineChoice[] }> {
  const json = await get("/api/machines");
  return { me: String(json.me), machines: Array.isArray(json.machines) ? (json.machines as MachineChoice[]) : [] };
}

/** A workspace made: `error` means it exists but its setup did not start, `warning` that its machine is over its limits. */
export interface Made {
  id: string;
  error?: string;
  warning?: string;
}

/** A create no machine takes yet: the request that waits for one, and each machine's reason. */
export interface Waiting {
  request: string;
  reasons: string[];
}

const text = (value: unknown) => (typeof value === "string" ? value : undefined);

/** Where a new workspace is asked to go: this machine, a machine by its id, or wherever Foundry picks. */
export type Placing = { on: "here" } | { on: "machine"; machine: string } | { on: "choose" };

/** A `Placing` as sent: a choice carries the `model` and `prompt` of the session a request that waits starts once it is placed. */
export type Where = Exclude<Placing, { on: "choose" }> | (Extract<Placing, { on: "choose" }> & { model: string; prompt?: string });

/** The request body that sends a workspace `where`: the machine named only for another machine or a choice. */
function placement(where: Where): Record<string, string | undefined> {
  switch (where.on) {
    case "here":
      return {};
    case "machine":
      return { machine: where.machine };
    case "choose":
      return { machine: "choose", model: where.model, prompt: where.prompt };
  }
}

/** Makes a workspace `where` it says. */
export async function createWorkspace(input: { project: string; base: string; name: string; where: Where }): Promise<Made | Waiting> {
  const { project, base, name, where } = input;
  const { status, json } = await post("/api/workspaces", { project, base, name, ...placement(where) });
  if (status === 202) return { request: String(json.request), reasons: Array.isArray(json.reasons) ? json.reasons.map(String) : [] };
  if (status !== 201) throw refused(status, json);
  return { id: String(json.id), error: text(json.error), warning: text(json.warning) };
}

/** A create waiting on this machine for one to qualify, as `GET /api/placements` lists it. */
export interface Placement {
  id: string;
  project: string;
  name: string;
  /** "placing" while its workspace is being made; "failed" when that did not work, with `error`. */
  state: "waiting" | "placing" | "failed";
  /** When it started waiting, in ms since the epoch. */
  waiting_since: number;
  /** Why no machine takes it, one per machine. */
  reasons: string[];
  error: string | null;
}

export const placementsKey = ["placements"];

/**
 * Whether a machine would take a task Foundry chooses the machine for: the one it would pick, one
 * with room, one at or over a limit (and which), one offline, or one it cannot say of (no numbers yet).
 */
export type Room = { kind: "pick" } | { kind: "room" } | { kind: "full"; over: string[] } | { kind: "offline" } | { kind: "unknown" };

/** Where a task Foundry chooses the machine for would go now, as the daemon's placement rule says (`GET /api/placements/preview`). */
export interface PlacementPreview {
  pick: string | null;
  /** Each machine the daemon places among, by id. */
  room: Record<string, Room>;
  /** Why each machine with numbers was passed over, in the daemon's words. */
  reasons: string[];
}

/** The daemon's preview; refused when the answer is not one, as from a daemon built before it answered one. */
export async function placementPreview(): Promise<PlacementPreview> {
  const json = await get("/api/placements/preview");
  if (typeof json.room !== "object" || json.room === null || !Array.isArray(json.reasons)) throw new ApiError("This daemon gives no placement preview.");
  return { pick: typeof json.pick === "string" ? json.pick : null, room: json.room as Record<string, Room>, reasons: json.reasons as string[] };
}

export async function listPlacements(): Promise<Placement[]> {
  const json = await get("/api/placements");
  return Array.isArray(json.requests) ? (json.requests as Placement[]) : [];
}

/** Cancels a waiting request, so it is never placed, or dismisses one that failed. */
export async function cancelPlacement(id: string): Promise<void> {
  const { status, json } = await post(`/api/placements/${id}/cancel`);
  if (status !== 204) throw refused(status, json);
}

/** Starts Claude Code in `workspace`; with a `prompt`, Claude Code starts on it as its first prompt. */
export async function startSession(workspace: string, model: string, prompt?: string): Promise<string> {
  const { status, json } = await post(`/api/workspaces/${workspace}/sessions`, prompt === undefined ? { model } : { model, prompt });
  if (status !== 201) throw refused(status, json);
  return String(json.id);
}

export async function startShell(workspace: string): Promise<string> {
  const { status, json } = await post(`/api/workspaces/${workspace}/shells`);
  if (status !== 201) throw refused(status, json);
  return String(json.id);
}

/** Archives a workspace: `null` when done, the blockers when it is held up and `force` is off. */
export async function archiveWorkspace(workspace: string, force: boolean): Promise<Blockers | null> {
  const { status, json } = await post(`/api/workspaces/${workspace}/archive`, { force });
  if (status === 204) return null;
  if (status === 409) {
    const list = (value: unknown) => (Array.isArray(value) ? value.map(String) : []);
    return {
      uncommitted: list(json.uncommitted),
      unpushed: list(json.unpushed),
      submodules: list(json.submodules),
      detached: json.detached === true,
      factorySessions: list(json.factory_sessions),
    };
  }
  throw refused(status, json);
}

/** One path a workspace changed since its base. Counts are `null` for a binary file. */
export interface FileChange {
  path: string;
  /** The path it was renamed from. */
  from: string | null;
  status: "added" | "modified" | "deleted" | "renamed" | "untracked";
  added: number | null;
  removed: number | null;
  /** Some of the change is not committed yet. */
  uncommitted: boolean;
  /** The hunks, or `null` when binary, a symlink or too large to send. */
  patch: string | null;
}

/** A commit on a workspace's branch: its short hash and the first line of its message. */
export interface Commit {
  hash: string;
  subject: string;
}

/** What a workspace changed since it left its base: commits on its branch, newest first, and every changed file. */
export interface Changes {
  base: string;
  commits: Commit[];
  files: FileChange[];
}

/**
 * What a workspace changed. A POST with no body, so the daemon carries the read to the machine
 * that owns the workspace; an owner on an older build refuses it (`400`), and one that cannot be
 * reached is `503` or `504`.
 */
export async function workspaceChanges(workspace: string): Promise<Changes> {
  const { status, json } = await post(`/api/workspaces/${workspace}/changes`);
  if (status !== 200) throw refused(status, json);
  return json as unknown as Changes;
}

/**
 * What one commit on a workspace's branch changed against its parent: that commit, and its files.
 * A POST with no body, carried to the machine that owns the workspace, as `workspaceChanges` is.
 */
export async function workspaceCommit(workspace: string, hash: string): Promise<Changes> {
  const { status, json } = await post(`/api/workspaces/${workspace}/commits/${encodeURIComponent(hash)}`);
  if (status !== 200) throw refused(status, json);
  return json as unknown as Changes;
}

/** A pull request from a workspace's branch, as GitHub has it. */
export interface PullRequest {
  number: number;
  title: string;
  url: string;
  state: "open" | "merged" | "closed";
  draft: boolean;
  /** Its checks rolled up: any failing, else any running, else passing; `none` when it has none. */
  checks: "none" | "pending" | "passing" | "failing";
  review: "none" | "required" | "approved" | "changes_requested";
}

/** Where a workspace's branch stands past this machine. */
export interface Shipping {
  branch: string;
  /** `origin` has the branch, as of this machine's last fetch or push. */
  pushed: boolean;
  /** Commits on the worktree's HEAD that no remote branch has. */
  unpushed: number;
  /** The newest pull request from the branch, once pushed, when GitHub answered and has one. */
  pr: PullRequest | null;
  /** GitHub was asked and could not answer, so `pr` says nothing. */
  unreachable: boolean;
}

/**
 * Where a workspace's branch stands. A POST with no body, so the daemon carries the read to the
 * machine that owns the workspace; an owner on an older build refuses it (`400`), and one that
 * cannot be reached is `503` or `504`.
 */
export async function workspaceShipping(workspace: string): Promise<Shipping> {
  const { status, json } = await post(`/api/workspaces/${workspace}/pr`);
  if (status !== 200) throw refused(status, json);
  return json as unknown as Shipping;
}

/** The newest step of a session's turn: a prompt, a tool about to run, or a question for you. */
export interface Step {
  kind: "prompt" | "tool" | "ask";
  /** Claude Code's name for the tool ("Bash", "Edit", an MCP tool's name…); only on a `tool` step. */
  tool?: string;
  /** The line to show, such as `$ cargo test` or `Edit src/a.rs`. For display only. */
  text: string;
}
/** What a session is for (its first prompt) and doing, from its hooks. */
export interface Brief {
  title: string | null;
  now: Step | null;
  /** What Claude said when its last turn ended, its lines kept and cut short, until the next prompt. */
  said?: string;
}
/** Briefs by session id: only this machine's sessions, since this daemon started. */
export type Briefs = Record<string, Brief>;

/** One step on a session's trail: a prompt, a tool call, a question, or the end of a turn (`done`, no text). `at` is when its hook arrived, in ms since the epoch. */
export interface Mark {
  kind: Step["kind"] | "done";
  /** Claude Code's name for the tool; only on a `tool` step. */
  tool?: string;
  text: string;
  at: number;
}

/**
 * Every step session `id` took since its daemon started, oldest first. A POST with no body, so the
 * daemon carries the read to the machine that owns the session; an owner on an older build refuses
 * it (`400`), and one that cannot be reached is `503` or `504`.
 */
export async function sessionTrail(id: string): Promise<Mark[]> {
  const { status, json } = await post(`/api/sessions/${id}/trail`);
  if (status !== 200) throw refused(status, json);
  return (json.steps ?? []) as Mark[];
}

/** The read of a session's trail: one entry per session, which every view of its steps shares. */
export const trailQuery = (session: string) => ({ queryKey: ["trail", session], queryFn: () => sessionTrail(session) });

/** The id of the machine whose daemon serves the UI: the only one that can end its terminals. */
export async function thisMachine(): Promise<string> {
  return String((await get("/api/machine")).id);
}

/**
 * How long the page waits for an install's answer. The install itself only takes the updater's
 * lock and writes two files, so a minute is ample; the carry layer's own limit is 15 minutes.
 */
const INSTALL_WAIT_MS = 60_000;

/**
 * Asks `machine` to install `tag`, its waiting release, wherever it is in the fleet. The answer
 * comes back as it came, status and body, since each status means something to the caller. With
 * no answer within a minute the call fails, as a dropped connection does: it may still have run.
 */
export async function installUpdate(machine: string, tag: string): Promise<{ status: number; json: Record<string, unknown> }> {
  const stop = new AbortController();
  const timer = setTimeout(() => stop.abort(), INSTALL_WAIT_MS);
  try {
    const response = await fetch(`/api/machines/${machine}/update`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ tag }),
      signal: stop.signal,
    });
    return await answered(response);
  } finally {
    clearTimeout(timer);
  }
}

/** The read of which machine serves the UI; it does not change while the page is open. */
export const machineQuery = { queryKey: ["machine"], queryFn: thisMachine, staleTime: Infinity };

export async function sessionBriefs(): Promise<Briefs> {
  return (await get("/api/briefs")) as Briefs;
}

/**
 * Ends a terminal: hangs up its child if it still runs and removes it, with its final screen. A
 * `404` means its owner no longer has it, so it is already gone and counts as ended.
 */
export async function closeTerminal(id: string): Promise<void> {
  const { status, json } = await post(`/api/terminals/${id}/close`);
  if (status !== 204 && status !== 404) throw refused(status, json);
}

/**
 * Names session `id`, shown in place of its first prompt on every machine; an empty name clears it.
 * The daemon carries it to the machine that owns the session, which cuts it to one line and hides
 * any secret in it.
 */
export async function renameSession(id: string, name: string): Promise<void> {
  const { status, json } = await post(`/api/sessions/${id}/rename`, { name });
  if (status !== 204) throw refused(status, json);
}

/** The largest file sent to a terminal or a workspace; the daemon refuses a larger one. */
export const MAX_FILE = 25 * 1024 * 1024;

/** The largest file sent to a workspace on another machine: what the link between machines carries. */
export const MAX_CARRIED_FILE = 4 * 1024 * 1024;

/** Sends `file` to terminal `id` of this machine, which keeps it beside the terminal until it is closed, and gives back the path it was kept at. */
export async function sendFile(id: string, file: File): Promise<string> {
  const response = await fetch(`/api/terminals/${id}/files?name=${encodeURIComponent(file.name)}`, { method: "POST", body: file });
  const { status, json } = await answered(response);
  if (status !== 201) throw refused(status, json);
  return String(json.path);
}

/** Sends `file` to workspace `id`, whose owner keeps it outside the worktree, and gives back the path it was kept at. */
export async function sendWorkspaceFile(id: string, file: File): Promise<string> {
  const response = await fetch(`/api/workspaces/${id}/files?name=${encodeURIComponent(file.name)}`, { method: "POST", body: file });
  const { status, json } = await answered(response);
  if (status !== 201) throw refused(status, json);
  return String(json.path);
}

/** Reads the Factory view's overview. */
export async function factoryOverview(): Promise<FactoryOverview> {
  return (await get("/api/factory")) as unknown as FactoryOverview;
}

/** Asks the lease holder to stop a run; the daemon's message, or its refusal as an `ApiError`. */
export async function stopRun(run: string): Promise<string> {
  const { status, json } = await post(`/api/factory/runs/${encodeURIComponent(run)}/stop`);
  if (status !== 200) throw refused(status, json);
  return typeof json.message === "string" && !unreadable(json) ? json.message : "Stop recorded.";
}

/** Saves the fleet's factory settings, every field; the settings as the daemon holds them. */
export async function saveFactorySettings(settings: FactorySettings): Promise<FactorySettings> {
  const { status, json } = await post("/api/factory/settings", settings);
  if (status !== 200) throw refused(status, json);
  const answered = json.settings as FactorySettings;
  // Only strings are given as unreadable: the model and effort are the ones sent, the numbers and switches are as held.
  return unreadable(json) ? { ...answered, model: settings.model, effort: settings.effort } : answered;
}

/** What a save of a project's factory setting answered: the setting, whether its strings are given as unreadable, and the default login the coordinator chose for a turn-on that named none (hidden like any other string while the store reads, and given in the clear only when the answer is `unreadable`). */
export interface ProjectFactorySaved {
  factory: ProjectFactory;
  unreadable: boolean;
  defaultLogin?: string;
}

/** Saves a project's factory setting, whole; no `logins` field names none (a coordinator on the previous release refuses a field it does not know, so none is sent rather than an empty list or null), and a priority left out keeps the stored one. Gives the setting as the daemon holds it, with the login the coordinator picked when none was named. */
export async function setProjectFactory(project: string, factory: { on: boolean; paused: boolean; logins?: string[]; priority?: Priority }): Promise<ProjectFactorySaved> {
  const { status, json } = await post(`/api/projects/${project}/factory`, factory);
  if (status !== 200) throw refused(status, json);
  // A coordinator on the previous release answers a blank turn-on with `login` alone: that is the one login.
  const answer = json.factory as Omit<ProjectFactory, "logins"> & { logins?: string[] };
  return {
    factory: { ...answer, logins: answer.logins ?? (answer.login ? [answer.login] : []) },
    unreadable: unreadable(json),
    ...(typeof json.default_login === "string" ? { defaultLogin: json.default_login } : {}),
  };
}

/** Saves the `host:vims` fleet settings, whole; the settings as the daemon holds them. */
export async function saveVimsHost(host: { owners: string[]; login: string; vcpu_limit: number }): Promise<VimsHost> {
  const { status, json } = await post("/api/factory/hosts/vims", host);
  if (status !== 200) throw refused(status, json);
  return { kind: "vims", ...(json.settings as Omit<VimsHost, "kind">) };
}

/** What a save of a project's Vims setting sends: the whole of it, with no login (the coordinator writes it at turn-on and refuses an edited one). */
export interface ProjectHostEdit {
  on: boolean;
  paused: boolean;
  template: string;
  gate_template: string;
}

/** Saves a project's host setting, whole; the setting as the coordinator holds it. A refusal of a project rule is an `ApiError` with the coordinator's reason. */
export async function setProjectHost(project: string, host: ProjectHostEdit): Promise<ProjectHost> {
  const { status, json } = await post(`/api/projects/${project}/host`, { kind: "vims", ...host });
  if (status !== 200) throw refused(status, json);
  return { kind: "vims", ...(json.host as Omit<ProjectHost, "kind">) };
}

/** When a schedule runs, in its own zone: every day, Monday to Friday, or one day a week, at `hour`:`minute` on a 24-hour clock. */
export type When =
  | { every: "day"; hour: number; minute: number }
  | { every: "weekday"; hour: number; minute: number }
  | { every: "week"; day: "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun"; hour: number; minute: number };

/**
 * A scheduled task: a prompt a project runs at set times, each run in a fresh workspace named
 * `<name>-<YYMMDD>-<HHMM>`. Times are milliseconds since the epoch; `fired` is the last slot
 * handed to placement, `null` until the first.
 */
export interface Schedule {
  id: string;
  project: string;
  /** The branch to start from; empty for the remote's default branch. */
  base: string;
  name: string;
  model: string;
  prompt: string;
  when: When;
  /** An IANA zone, such as `Australia/Brisbane`. */
  zone: string;
  paused: boolean;
  armed: number;
  fired: number | null;
}
