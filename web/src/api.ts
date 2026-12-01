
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
  name?: string | null;
}
export interface MachineSample {
  load_per_core: number;
  free_memory: number;
  free_disk: number;
  sessions: number;
  update_refused?: string | null;
  version?: string | null;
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
  factory?: FactorySettings;
  project_factory?: Record<string, ProjectFactory>;
  host?: { vims?: VimsHost };
  project_host?: Record<string, ProjectHost>;
  schedules?: Record<string, Schedule>;
}
export interface VimsHost {
  kind: "vims";
  owners: string[];
  login: string;
  vcpu_limit: number;
}
export interface ProjectHost {
  kind: "vims";
  on?: boolean;
  paused?: boolean;
  login?: string;
  template?: string;
  gate_template?: string;
}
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

export interface GatewayKeys {
  key: boolean;
  management: boolean;
}
export interface MachineHeld {
  logins: string[];
  skill: boolean;
  default?: string | null;
  gateway?: GatewayKeys | null;
  vims?: boolean | null;
}

export interface Capabilities {
  machine_settings: boolean;
  hosts: boolean;
}

export type UiMessage =
  | {
      type: "state";
      protocol: number;
      records: AnyRecord[];
      settings: SharedSettings;
      online?: string[];
      held?: Record<string, MachineHeld>;
      protocols?: Record<string, number>;
      status?: Record<string, MachineStatus>;
      acting?: string;
      capabilities?: Record<string, Capabilities>;
    }
  | { type: "held"; protocol: number; machine: string; held: MachineHeld }
  | { type: "record"; protocol: number; record: AnyRecord }
  | { type: "settings"; protocol: number; settings: SharedSettings; acting?: string }
  | { type: "factory_status"; protocol: number; status: FactoryStatus };

export type MachineStatus = "online" | "offline" | "unknown";

export interface FactorySettings {
  paused: boolean;
  poll_seconds: number;
  feedback_seconds: number;
  max_runs: number;
  max_gates: number;
  model: string;
  effort: string;
}
export type Priority = "high" | "normal" | "low";
export interface ProjectFactory {
  on: boolean;
  logins: string[];
  login: string;
  paused: boolean;
  priority: Priority;
}
export type NotHolding = { kind: "no_token"; login: string } | { kind: "held_by"; machine: string; generation: number };
export interface FactoryWaiting {
  issue: number;
  title: string;
  reason: string;
  run?: string | null;
  parts?: RunParts;
}
export interface RunParts {
  owner: string;
  repo: string;
  issue: number;
  attempt: number;
}
export interface LiveRun {
  run: string;
  parts?: RunParts;
  title: string;
  step: string;
  machine: string;
  gate_retries_used: number;
  minutes_used: number;
  workspaces: string[];
  sessions: string[];
  holds_slot?: boolean;
  holds_gate?: boolean;
  relaunching?: boolean;
  host?: RunHost | null;
  gating?: boolean;
  pr_url?: string | null;
}
export interface RunHost {
  kind: "vims";
  workspace: string;
  unreachable: boolean;
  waits_on?: string | null;
}
export interface HeldUp {
  run: string;
  parts?: RunParts;
  kind: "stuck" | "needs_info";
  reason: string;
  workspaces?: string[];
  pr_url?: string | null;
}
export interface FinishedRun {
  run: string;
  parts?: RunParts;
  title: string;
  outcome: "pr-open" | "stuck" | "needs-info";
  pr_end: "merged" | "closed" | null;
  pr_url: string | null;
}
export interface ForeignClaim {
  issue: number;
  title: string;
  state: string;
}
export type ActingAs = ({ kind: "app"; slug: string } | { kind: "login"; login: string }) & {
  text?: string;
};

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
  credential?: ActingAs | null;
  to_remove?: ToRemove[];
}
export interface ToRemove {
  kind: "vims";
  run: string;
  name: string;
}
export interface FactoryOverview {
  settings: FactorySettings;
  projects: { id: string; name: string; factory: ProjectFactory; writer: string | null; status: FactoryStatus | null }[];
}

export interface Blockers {
  uncommitted: string[];
  unpushed: string[];
  submodules: string[];
  detached: boolean;
  factorySessions: string[];
}

export const HIDDEN_BEFORE_FLAG = "[hidden: the secret store could not be read]";

function holdsPreFlagText(value: unknown): boolean {
  if (typeof value === "string") return value === HIDDEN_BEFORE_FLAG;
  if (Array.isArray(value)) return value.some(holdsPreFlagText);
  if (value !== null && typeof value === "object") return Object.values(value).some(holdsPreFlagText);
  return false;
}

export function unreadable(answer: Record<string, unknown>): boolean {
  return typeof answer.unreadable === "boolean" ? answer.unreadable : holdsPreFlagText(answer);
}

export class ApiError extends Error {
  readonly status?: number;
  readonly reason?: string;
  readonly field?: string;
  constructor(message: string, status?: number, reason?: string, field?: string) {
    super(message);
    this.status = status;
    this.reason = reason;
    this.field = field;
  }
}

export function cannotFetch(error: unknown): boolean {
  return error instanceof ApiError && error.reason === "git_fetch";
}

export async function post(path: string, body?: unknown, { signal }: { signal?: AbortSignal } = {}): Promise<{ status: number; json: Record<string, unknown> }> {
  const response = await fetch(path, {
    method: "POST",
    headers: body === undefined ? undefined : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal,
  });
  return answered(response);
}

async function answered(response: Response): Promise<{ status: number; json: Record<string, unknown> }> {
  let json: Record<string, unknown> = {};
  let text = "";
  try {
    text = await response.text();
  } catch (error) {
    if (!(error instanceof TypeError)) throw error;
  }
  try {
    const parsed: unknown = JSON.parse(text);
    if (parsed && typeof parsed === "object") json = parsed as Record<string, unknown>;
  } catch {
  }
  return { status: response.status, json };
}

export function refused(status: number, json: Record<string, unknown>): ApiError {
  return new ApiError(typeof json.error === "string" ? json.error : `request failed (${status})`, status, typeof json.reason === "string" ? json.reason : undefined, typeof json.field === "string" ? json.field : undefined);
}

export async function get(path: string): Promise<Record<string, unknown>> {
  const response = await fetch(path);
  let json: Record<string, unknown> = {};
  try {
    json = (await response.json()) as Record<string, unknown>;
  } catch {
  }
  if (!response.ok) throw refused(response.status, json);
  return json;
}

export interface MachineChoice {
  id: string;
  name: string;
  online: boolean;
}

export async function listMachines(): Promise<{ me: string; machines: MachineChoice[] }> {
  const json = await get("/api/machines");
  return { me: String(json.me), machines: Array.isArray(json.machines) ? (json.machines as MachineChoice[]) : [] };
}

export interface Made {
  id: string;
  error?: string;
  warning?: string;
}

export interface Waiting {
  request: string;
  reasons: string[];
}

const text = (value: unknown) => (typeof value === "string" ? value : undefined);

export type Placing = { on: "here" } | { on: "machine"; machine: string } | { on: "choose" };

export type Where = Exclude<Placing, { on: "choose" }> | (Extract<Placing, { on: "choose" }> & { model: string; prompt?: string });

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

export async function createWorkspace(input: { project: string; base: string; name: string; where: Where }): Promise<Made | Waiting> {
  const { project, base, name, where } = input;
  const { status, json } = await post("/api/workspaces", { project, base, name, ...placement(where) });
  if (status === 202) return { request: String(json.request), reasons: Array.isArray(json.reasons) ? json.reasons.map(String) : [] };
  if (status !== 201) throw refused(status, json);
  return { id: String(json.id), error: text(json.error), warning: text(json.warning) };
}

export interface Placement {
  id: string;
  project: string;
  name: string;
  state: "waiting" | "placing" | "failed";
  waiting_since: number;
  reasons: string[];
  error: string | null;
}

export const placementsKey = ["placements"];

export type Room = { kind: "pick" } | { kind: "room" } | { kind: "full"; over: string[] } | { kind: "offline" } | { kind: "unknown" };

export interface PlacementPreview {
  pick: string | null;
  room: Record<string, Room>;
  reasons: string[];
}

export async function placementPreview(): Promise<PlacementPreview> {
  const json = await get("/api/placements/preview");
  if (typeof json.room !== "object" || json.room === null || !Array.isArray(json.reasons)) throw new ApiError("This daemon gives no placement preview.");
  return { pick: typeof json.pick === "string" ? json.pick : null, room: json.room as Record<string, Room>, reasons: json.reasons as string[] };
}

export async function listPlacements(): Promise<Placement[]> {
  const json = await get("/api/placements");
  return Array.isArray(json.requests) ? (json.requests as Placement[]) : [];
}

export async function cancelPlacement(id: string): Promise<void> {
  const { status, json } = await post(`/api/placements/${id}/cancel`);
  if (status !== 204) throw refused(status, json);
}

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

export interface FileChange {
  path: string;
  from: string | null;
  status: "added" | "modified" | "deleted" | "renamed" | "untracked";
  added: number | null;
  removed: number | null;
  uncommitted: boolean;
  patch: string | null;
}

export interface Commit {
  hash: string;
  subject: string;
}

export interface Changes {
  base: string;
  commits: Commit[];
  files: FileChange[];
}

export async function workspaceChanges(workspace: string): Promise<Changes> {
  const { status, json } = await post(`/api/workspaces/${workspace}/changes`);
  if (status !== 200) throw refused(status, json);
  return json as unknown as Changes;
}

export async function workspaceCommit(workspace: string, hash: string): Promise<Changes> {
  const { status, json } = await post(`/api/workspaces/${workspace}/commits/${encodeURIComponent(hash)}`);
  if (status !== 200) throw refused(status, json);
  return json as unknown as Changes;
}

export interface PullRequest {
  number: number;
  title: string;
  url: string;
  state: "open" | "merged" | "closed";
  draft: boolean;
  checks: "none" | "pending" | "passing" | "failing";
  review: "none" | "required" | "approved" | "changes_requested";
}

export interface Shipping {
  branch: string;
  pushed: boolean;
  unpushed: number;
  pr: PullRequest | null;
  unreachable: boolean;
}

export async function workspaceShipping(workspace: string): Promise<Shipping> {
  const { status, json } = await post(`/api/workspaces/${workspace}/pr`);
  if (status !== 200) throw refused(status, json);
  return json as unknown as Shipping;
}

export interface Step {
  kind: "prompt" | "tool" | "ask";
  tool?: string;
  text: string;
}
export interface Brief {
  title: string | null;
  now: Step | null;
  said?: string;
}
export type Briefs = Record<string, Brief>;

export interface Mark {
  kind: Step["kind"] | "done";
  tool?: string;
  text: string;
  at: number;
}

export async function sessionTrail(id: string): Promise<Mark[]> {
  const { status, json } = await post(`/api/sessions/${id}/trail`);
  if (status !== 200) throw refused(status, json);
  return (json.steps ?? []) as Mark[];
}

export const trailQuery = (session: string) => ({ queryKey: ["trail", session], queryFn: () => sessionTrail(session) });

export async function thisMachine(): Promise<string> {
  return String((await get("/api/machine")).id);
}

const INSTALL_WAIT_MS = 60_000;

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

export const machineQuery = { queryKey: ["machine"], queryFn: thisMachine, staleTime: Infinity };

export async function sessionBriefs(): Promise<Briefs> {
  return (await get("/api/briefs")) as Briefs;
}

export async function closeTerminal(id: string): Promise<void> {
  const { status, json } = await post(`/api/terminals/${id}/close`);
  if (status !== 204 && status !== 404) throw refused(status, json);
}

export async function renameSession(id: string, name: string): Promise<void> {
  const { status, json } = await post(`/api/sessions/${id}/rename`, { name });
  if (status !== 204) throw refused(status, json);
}

export const MAX_FILE = 25 * 1024 * 1024;

export const MAX_CARRIED_FILE = 4 * 1024 * 1024;

export async function sendFile(id: string, file: File): Promise<string> {
  const response = await fetch(`/api/terminals/${id}/files?name=${encodeURIComponent(file.name)}`, { method: "POST", body: file });
  const { status, json } = await answered(response);
  if (status !== 201) throw refused(status, json);
  return String(json.path);
}

export async function sendWorkspaceFile(id: string, file: File): Promise<string> {
  const response = await fetch(`/api/workspaces/${id}/files?name=${encodeURIComponent(file.name)}`, { method: "POST", body: file });
  const { status, json } = await answered(response);
  if (status !== 201) throw refused(status, json);
  return String(json.path);
}

export async function factoryOverview(): Promise<FactoryOverview> {
  return (await get("/api/factory")) as unknown as FactoryOverview;
}

export async function stopRun(run: string): Promise<string> {
  const { status, json } = await post(`/api/factory/runs/${encodeURIComponent(run)}/stop`);
  if (status !== 200) throw refused(status, json);
  return typeof json.message === "string" && !unreadable(json) ? json.message : "Stop recorded.";
}

export async function saveFactorySettings(settings: FactorySettings): Promise<FactorySettings> {
  const { status, json } = await post("/api/factory/settings", settings);
  if (status !== 200) throw refused(status, json);
  const answered = json.settings as FactorySettings;
  return unreadable(json) ? { ...answered, model: settings.model, effort: settings.effort } : answered;
}

export interface ProjectFactorySaved {
  factory: ProjectFactory;
  unreadable: boolean;
  defaultLogin?: string;
}

export async function setProjectFactory(project: string, factory: { on: boolean; paused: boolean; logins?: string[]; priority?: Priority }): Promise<ProjectFactorySaved> {
  const { status, json } = await post(`/api/projects/${project}/factory`, factory);
  if (status !== 200) throw refused(status, json);
  const answer = json.factory as Omit<ProjectFactory, "logins"> & { logins?: string[] };
  return {
    factory: { ...answer, logins: answer.logins ?? (answer.login ? [answer.login] : []) },
    unreadable: unreadable(json),
    ...(typeof json.default_login === "string" ? { defaultLogin: json.default_login } : {}),
  };
}

export async function saveVimsHost(host: { owners: string[]; login: string; vcpu_limit: number }): Promise<VimsHost> {
  const { status, json } = await post("/api/factory/hosts/vims", host);
  if (status !== 200) throw refused(status, json);
  return { kind: "vims", ...(json.settings as Omit<VimsHost, "kind">) };
}

export interface ProjectHostEdit {
  on: boolean;
  paused: boolean;
  template: string;
  gate_template: string;
}

export async function setProjectHost(project: string, host: ProjectHostEdit): Promise<ProjectHost> {
  const { status, json } = await post(`/api/projects/${project}/host`, { kind: "vims", ...host });
  if (status !== 200) throw refused(status, json);
  return { kind: "vims", ...(json.host as Omit<ProjectHost, "kind">) };
}

export type When =
  | { every: "day"; hour: number; minute: number }
  | { every: "weekday"; hour: number; minute: number }
  | { every: "week"; day: "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun"; hour: number; minute: number };

export interface Schedule {
  id: string;
  project: string;
  base: string;
  name: string;
  model: string;
  prompt: string;
  when: When;
  zone: string;
  paused: boolean;
  armed: number;
  fired: number | null;
}
