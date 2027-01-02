import { MAX_FILE_BYTES } from "./generated/limits";
import type {
  ActingAs,
  AgentModel,
  AnyRecord,
  Capabilities,
  CliUpdate,
  FactorySettings,
  FactoryStatus,
  FinishedRun as FinishedRunFields,
  ForeignClaim,
  GatewayKeys,
  GivenAnswer,
  HeldUp as HeldUpFields,
  HostSession,
  HostSettings,
  HostWorkspace,
  IssueKey,
  Lesson,
  LessonId,
  Limits,
  LiveRun as LiveRunFields,
  MachineHeld,
  MachineSample,
  MachineStatus,
  ManualWorkspace,
  NotHolding,
  PoolLine,
  PoolMode,
  PoolState,
  Priority,
  Project,
  ProjectFactory,
  ProjectHost,
  Provider,
  Rec,
  RunOnHost,
  RunParts,
  Schedule,
  Session,
  SessionState,
  SharedSettings,
  Skill,
  SkillId,
  Stamp,
  Terminal,
  TerminalState,
  UiMessage,
  UnendedRun,
  Waiting as WaitingFields,
  When,
  WithParts,
  Workspace,
} from "./generated/wire";
import type {
  Blockers,
  Brief,
  Changes,
  Chosen,
  Commit,
  DirectorThreadEntry,
  DirectorThreadList,
  DirectorWorkShown,
  FactoryOverview,
  FileChange,
  FleetSettingsSaved,
  Digest,
  FoundIssue,
  FoundState,
  HostSettingsSaved,
  IssueSearch,
  MachineChoice,
  MachineList,
  Made,
  Mark,
  OpenDecision,
  Placement,
  PlacementPreview,
  PlacementWaiting,
  ProjectFactoryAsk,
  ProjectFactorySaved,
  ProjectHostAsk,
  ProjectHostSaved,
  PullRequest,
  Room,
  RunEvents,
  RunFinding,
  RunFindings,
  SessionStartAsk,
  PullFile,
  ReadyPull,
  Shipping,
  SkippedProject,
  Step,
  StopRecorded,
  Written,
} from "./generated/rest";

export type {
  ActingAs,
  AnyRecord,
  Capabilities,
  CliUpdate,
  FactorySettings,
  FactoryStatus,
  ForeignClaim,
  GatewayKeys,
  HostSession,
  IssueKey,
  Lesson,
  LessonId,
  Limits,
  MachineHeld,
  MachineSample,
  MachineStatus,
  ManualWorkspace,
  NotHolding,
  PoolLine,
  PoolMode,
  PoolState,
  Priority,
  Project,
  ProjectFactory,
  ProjectHost,
  Rec,
  RunParts,
  Schedule,
  Session,
  SessionState,
  SharedSettings,
  Skill,
  SkillId,
  Terminal,
  TerminalState,
  UiMessage,
  UnendedRun,
  When,
  Workspace,
};
export type {
  Blockers,
  Brief,
  Changes,
  Chosen,
  Commit,
  DirectorThreadEntry,
  DirectorWorkShown,
  FactoryOverview,
  FileChange,
  Digest,
  FoundIssue,
  FoundState,
  IssueSearch,
  MachineChoice,
  Made,
  Mark,
  Placement,
  PlacementPreview,
  ProjectFactorySaved,
  PullRequest,
  Room,
  RunFinding,
  RunFindings,
  PullFile,
  ReadyPull,
  Shipping,
  SkippedProject,
  Step,
};
export type Waiting = PlacementWaiting;
export type FactoryWaiting = WithParts<WaitingFields>;
export type LiveRun = WithParts<LiveRunFields>;
export type HeldUp = WithParts<HeldUpFields>;
export type FinishedRun = WithParts<FinishedRunFields>;
export type VimsHost = Extract<HostSettings, { kind: "vims" }>;
export type RunHost = RunOnHost;
export type ToRemove = HostWorkspace;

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
  readonly runs?: UnendedRun[];
  constructor(message: string, status?: number, reason?: string, field?: string, runs?: UnendedRun[]) {
    super(message);
    this.status = status;
    this.reason = reason;
    this.field = field;
    this.runs = runs;
  }
}

export function refusedField<K extends string>(error: unknown, keys: readonly K[]): K | undefined {
  return error instanceof ApiError && keys.some((key) => key === error.field) ? (error.field as K) : undefined;
}

export function cannotFetch(error: unknown): boolean {
  return (error instanceof ApiError && error.reason === "git_fetch") || usedStoredToken(error);
}

export function usedStoredToken(error: unknown): boolean {
  return error instanceof ApiError && error.reason === "git_fetch_token";
}

export const unreachable = (): string => `Can't reach the daemon at ${location.host}. Check your connection, then try again.`;

export async function reach(path: string, init?: RequestInit): Promise<Response> {
  try {
    return await (init === undefined ? fetch(path) : fetch(path, init));
  } catch (error) {
    if (error instanceof TypeError) throw new TypeError(unreachable(), { cause: error });
    throw error;
  }
}

export async function post(path: string, body?: unknown, { signal }: { signal?: AbortSignal } = {}): Promise<{ status: number; json: Record<string, unknown> }> {
  const response = await reach(path, {
    method: "POST",
    headers: body === undefined ? undefined : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
    signal,
  });
  return answered(response);
}

export async function answered(response: Response): Promise<{ status: number; json: Record<string, unknown> }> {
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

const unendedRuns = (value: unknown): UnendedRun[] | undefined =>
  Array.isArray(value) ? value.filter((run): run is UnendedRun => typeof run?.run === "string" && typeof run?.step === "string") : undefined;

const noReason = (status: number): string => `The daemon answered ${status} and gave no reason. Try again.`;

export function refused(status: number, json: Record<string, unknown>): ApiError {
  return new ApiError(typeof json.error === "string" ? json.error : noReason(status), status, typeof json.reason === "string" ? json.reason : undefined, typeof json.field === "string" ? json.field : undefined, unendedRuns(json.runs));
}

export async function searchIssues(query: { q: string; project?: string; state?: FoundState }): Promise<IssueSearch> {
  const { status, json } = await post("/api/issues/search", query);
  if (status !== 200) throw refused(status, json);
  return {
    items: Array.isArray(json.items) ? (json.items as FoundIssue[]) : [],
    skipped: Array.isArray(json.skipped) ? (json.skipped as SkippedProject[]) : [],
  };
}

export async function get(path: string): Promise<Record<string, unknown>> {
  const response = await reach(path);
  const { status, json } = await answered(response);
  if (!response.ok) throw refused(status, json);
  return json;
}

const listed = <T>(value: unknown) => (Array.isArray(value) ? (value as T[]) : []);

export async function digest(since: number): Promise<Digest> {
  const json = await get(`/api/digest?since=${since}`);
  return {
    from: typeof json.from === "number" ? json.from : since,
    needs_you: listed(json.needs_you),
    wedged_runs: listed(json.wedged_runs),
    wedged_slots: listed(json.wedged_slots),
    ready: listed(json.ready),
    merged: listed(json.merged),
    merged_by_factory: listed(json.merged_by_factory),
    held: listed(json.held),
    ended: listed(json.ended),
    scheduled: listed(json.scheduled),
  };
}

export async function listMachines(): Promise<MachineList> {
  const json = await get("/api/machines");
  return { me: String(json.me), machines: Array.isArray(json.machines) ? (json.machines as MachineChoice[]) : [] };
}

const text = (value: unknown) => (typeof value === "string" ? value : undefined);

export type Placing = { on: "here" } | { on: "machine"; machine: string } | { on: "choose" } | { on: "vims" };

export type Where =
  | Exclude<Placing, { on: "choose" } | { on: "vims" }>
  | (Extract<Placing, { on: "choose" }> & { model: string; prompt?: string; effort?: string })
  | (Extract<Placing, { on: "vims" }> & { model: string; prompt?: string });

function placement(where: Where): Record<string, string | undefined> {
  switch (where.on) {
    case "here":
      return {};
    case "machine":
      return { machine: where.machine };
    case "choose":
      return { machine: "choose", model: where.model, prompt: where.prompt, effort: where.effort };
    case "vims":
      return { machine: "vims", model: where.model, prompt: where.prompt };
  }
}

export async function createWorkspace(input: { project: string; base: string; name: string; where: Where; pr?: number }): Promise<Made | Chosen<Made> | Waiting> {
  const { project, base, name, where, pr } = input;
  const { status, json } = await post("/api/workspaces", pr !== undefined ? { project, name, pr, ...placement(where) } : { project, base, name, ...placement(where) });
  if (status === 202) return { request: String(json.request), reasons: Array.isArray(json.reasons) ? json.reasons.map(String) : [] };
  if (status !== 201) throw refused(status, json);
  const made: Made = { id: String(json.id), error: text(json.error), warning: text(json.warning) };
  return where.on === "choose" ? { ...made, machine: String(json.machine) } : made;
}

export async function placementPreview(): Promise<PlacementPreview> {
  const json = await get("/api/placements/preview");
  if (typeof json.room !== "object" || json.room === null || !Array.isArray(json.reasons)) throw new ApiError("This daemon gives no placement preview.");
  return { pick: typeof json.pick === "string" ? json.pick : null, room: json.room as PlacementPreview["room"], reasons: json.reasons as string[] };
}

export async function listPlacements(): Promise<Placement[]> {
  const json = await get("/api/placements");
  return Array.isArray(json.requests) ? (json.requests as Placement[]) : [];
}

export async function cancelPlacement(id: string): Promise<void> {
  const { status, json } = await post(`/api/placements/${id}/cancel`);
  if (status !== 204) throw refused(status, json);
}

export type SessionPick = Omit<SessionStartAsk, "prompt">;

export async function startSession(workspace: string, pick: SessionPick, prompt?: string): Promise<string> {
  const body = {
    model: pick.model,
    ...(pick.provider === "codex" || pick.provider === "antigravity" || pick.provider === "grok" ? { provider: pick.provider } : {}),
    ...(pick.effort === undefined ? {} : { effort: pick.effort }),
    ...(pick.account === undefined ? {} : { account: pick.account }),
    ...(pick.try_again ? { try_again: true } : {}),
    ...(prompt === undefined ? {} : { prompt }),
  };
  const { status, json } = await post(`/api/workspaces/${workspace}/sessions`, body);
  if (status !== 201) throw refused(status, json);
  return String(json.id);
}

export async function stopSession(session: string): Promise<void> {
  const { status, json } = await post(`/api/sessions/${encodeURIComponent(session)}/stop`);
  if (status !== 204) throw refused(status, json);
}

export async function takeOver(session: string): Promise<void> {
  const { status, json } = await post(`/api/sessions/${encodeURIComponent(session)}/take-over`);
  if (status !== 204) throw refused(status, json);
}

export async function handBack(session: string): Promise<void> {
  const { status, json } = await post(`/api/sessions/${encodeURIComponent(session)}/hand-back`);
  if (status !== 204) throw refused(status, json);
}

export async function resumeSession(session: string): Promise<void> {
  const { status, json } = await post(`/api/sessions/${encodeURIComponent(session)}/resume`);
  if (status !== 204) throw refused(status, json);
}

export async function resumeRun(run: string, message = ""): Promise<void> {
  const text = message.trim();
  const { status, json } = await post(`/api/factory/runs/${encodeURIComponent(run)}/resume`, text ? { message: text } : undefined);
  if (status !== 200) throw refused(status, json);
}

export async function unsettleSession(session: string): Promise<string> {
  const { status, json } = await post(`/api/sessions/${encodeURIComponent(session)}/unsettle`);
  if (status !== 200) throw refused(status, json);
  return String(json.terminal);
}

export async function forgetSession(session: string): Promise<void> {
  const { status, json } = await post(`/api/sessions/${encodeURIComponent(session)}/forget`);
  if (status !== 204) throw refused(status, json);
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
      error: typeof json.error === "string" ? json.error : "",
      uncommitted: list(json.uncommitted),
      unpushed: list(json.unpushed),
      submodules: list(json.submodules),
      detached: json.detached === true,
      factory_sessions: list(json.factory_sessions),
    };
  }
  throw refused(status, json);
}

export async function workspaceChanges(workspace: string): Promise<Changes> {
  const { status, json } = await post(`/api/workspaces/${workspace}/changes`);
  if (status !== 200) throw refused(status, json);
  return json as Changes;
}

export async function workspaceCommit(workspace: string, hash: string): Promise<Changes> {
  const { status, json } = await post(`/api/workspaces/${workspace}/commits/${encodeURIComponent(hash)}`);
  if (status !== 200) throw refused(status, json);
  return json as Changes;
}

export async function workspaceShipping(workspace: string): Promise<Shipping> {
  const { status, json } = await post(`/api/workspaces/${workspace}/pr`);
  if (status !== 200) throw refused(status, json);
  return json as Shipping;
}

export type Briefs = Record<string, Brief>;

export async function sessionTrail(id: string): Promise<Mark[]> {
  const { status, json } = await post(`/api/sessions/${id}/trail`);
  if (status !== 200) throw refused(status, json);
  return (json.steps ?? []) as Mark[];
}

export async function thisMachine(): Promise<string> {
  return String((await get("/api/machine")).id);
}

const INSTALL_WAIT_MS = 60_000;

async function postForAMinute(url: string, body: unknown): Promise<{ status: number; json: Record<string, unknown> }> {
  const stop = new AbortController();
  const timer = setTimeout(() => stop.abort(), INSTALL_WAIT_MS);
  try {
    return await post(url, body, { signal: stop.signal });
  } finally {
    clearTimeout(timer);
  }
}

export const installUpdate = (machine: string, tag: string) => postForAMinute(`/api/machines/${machine}/update`, { tag });

export const updateCli = (machine: string, provider: Provider) => postForAMinute(`/api/machines/${machine}/cli-update`, { provider });

export const machineQuery = { queryKey: ["machine"], queryFn: thisMachine, staleTime: Infinity, retry: 3 };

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

export const MAX_FILE = MAX_FILE_BYTES;

export const MAX_CARRIED_FILE = 4 * 1024 * 1024;

async function upload(owner: string, file: File, signal?: AbortSignal): Promise<string> {
  const response = await reach(`${owner}/files?name=${encodeURIComponent(file.name)}`, { method: "POST", body: file, signal });
  const { status, json } = await answered(response);
  if (status !== 201) throw refused(status, json);
  if (typeof json.path !== "string" || json.path.trim() === "") throw new ApiError("The daemon's answer did not say where it kept the file. Try again.", status);
  return json.path;
}

export async function sendFile(id: string, file: File): Promise<string> {
  return upload(`/api/terminals/${id}`, file);
}

export async function sendWorkspaceFile(id: string, file: File, signal?: AbortSignal): Promise<string> {
  return upload(`/api/workspaces/${id}`, file, signal);
}

export async function factoryOverview(): Promise<FactoryOverview> {
  return (await get("/api/factory")) as FactoryOverview;
}

export type RunEvent = Pick<RunEvents["events"][number], "event" | "generation" | "ms" | "data">;

export async function runEvents(run: string): Promise<RunEvent[]> {
  const { events } = (await get(`/api/factory/runs/${encodeURIComponent(run)}`)) as Partial<RunEvents>;
  return Array.isArray(events) ? events : [];
}

export async function stopRun(run: string): Promise<string> {
  const { status, json } = await post(`/api/factory/runs/${encodeURIComponent(run)}/stop`);
  if (status !== 200) throw refused(status, json);
  const { message } = json as Partial<Written<StopRecorded>>;
  return typeof message === "string" && !unreadable(json) ? message : "Stop recorded.";
}

const findingsOf = (json: Record<string, unknown>): RunFindings => ({
  findings: Array.isArray(json.findings) ? (json.findings as RunFinding[]) : [],
  council_stop: json.council_stop === true,
});

export async function runFindings(run: string): Promise<RunFindings> {
  return findingsOf(await get(`/api/factory/runs/${encodeURIComponent(run)}/findings`));
}

export async function settleFindings(run: string, ids: string[], reason: string): Promise<RunFindings> {
  const { status, json } = await post(`/api/factory/runs/${encodeURIComponent(run)}/settle`, { ids, reason });
  if (status !== 200) throw refused(status, json);
  return unreadable(json) ? runFindings(run) : findingsOf(json);
}

async function decisionFrom(run: string, path: string, body: object): Promise<OpenDecision> {
  const { status, json } = await post(`/api/factory/runs/${encodeURIComponent(run)}/${path}`, body);
  if (status !== 200) throw refused(status, json);
  return json as unknown as OpenDecision;
}

export const openDecision = (run: string) => decisionFrom(run, "decision", {});

export async function answerDecision(run: string, answers?: GivenAnswer[]): Promise<OpenDecision> {
  const told = await decisionFrom(run, "answer", answers ? { answers } : {});
  return unreadable(told as unknown as Record<string, unknown>) ? openDecision(run) : told;
}

export async function runPull(run: string): Promise<ReadyPull> {
  const { status, json } = await post(`/api/factory/runs/${encodeURIComponent(run)}/pull`);
  if (status !== 200) throw refused(status, json);
  return json as unknown as ReadyPull;
}

export async function mergeRun(run: string): Promise<void> {
  const { status, json } = await post(`/api/factory/runs/${encodeURIComponent(run)}/merge`);
  if (status !== 200) throw refused(status, json);
}

export async function resolveConflictsRun(run: string): Promise<void> {
  const { status, json } = await post(`/api/factory/runs/${encodeURIComponent(run)}/resolve-conflicts`);
  if (status !== 200) throw refused(status, json);
}

export async function rerunChecksRun(run: string): Promise<void> {
  const { status, json } = await post(`/api/factory/runs/${encodeURIComponent(run)}/rerun-checks`);
  if (status !== 200) throw refused(status, json);
}

export async function fixChecksRun(run: string): Promise<void> {
  const { status, json } = await post(`/api/factory/runs/${encodeURIComponent(run)}/fix-checks`);
  if (status !== 200) throw refused(status, json);
}

export type QueueAct = { do: "add"; head: string; waives: string[] } | { do: "next" } | { do: "take-out" };

export async function queueRun(run: string, act: QueueAct): Promise<void> {
  const { status, json } = await post(`/api/factory/runs/${encodeURIComponent(run)}/queue`, act);
  if (status !== 200) throw refused(status, json);
}

export async function tryMergeQueueAgain(project: string): Promise<void> {
  const { status, json } = await post(`/api/projects/${encodeURIComponent(project)}/merge-queue/try-again`);
  if (status !== 200) throw refused(status, json);
}

export async function setIssueLabels(project: string, issue: IssueKey, change: { priority?: "high" | "normal"; postponed?: boolean }): Promise<void> {
  const { status, json } = await post(`/api/projects/${encodeURIComponent(project)}/issues/${issue}/labels`, change);
  if (status !== 200) throw refused(status, json);
}

export type FactorySave = Omit<FactorySettings, "codex"> & { codex?: AgentModel | null };

export async function saveFactorySettings(settings: FactorySave, codexRead?: AgentModel, defaultsRead?: FactorySettings["project_defaults"]): Promise<FactorySettings> {
  const { status, json } = await post("/api/factory/settings", settings);
  if (status !== 200) throw refused(status, json);
  const { settings: saved } = json as Written<FleetSettingsSaved>;
  if (!unreadable(json)) return saved;
  const { project_defaults: hidden, ...answered } = saved;
  const defaults = hidden && (settings.project_defaults ?? defaultsRead);
  const codex = answered.codex && (settings.codex ?? codexRead ?? answered.codex);
  return { ...answered, model: settings.model, effort: settings.effort, ...(codex && { codex }), ...(defaults && { project_defaults: defaults }) };
}

export async function setProjectFactory(project: string, factory: Omit<ProjectFactoryAsk, "login">): Promise<Written<ProjectFactorySaved>> {
  const { status, json } = await post(`/api/projects/${project}/factory`, factory);
  if (status !== 200) throw refused(status, json);
  const answer = json.factory as Omit<ProjectFactory, "logins"> & { logins?: string[] };
  return {
    factory: { ...answer, logins: answer.logins ?? (answer.login ? [answer.login] : []) },
    unreadable: unreadable(json),
    ...(typeof json.default_login === "string" ? { default_login: json.default_login } : {}),
  };
}

export async function saveVimsHost(host: { login: string; vcpu_limit: number; relay: boolean }): Promise<VimsHost> {
  const { status, json } = await post("/api/factory/hosts/vims", host);
  if (status !== 200) throw refused(status, json);
  const { settings }: { settings: Omit<VimsHost, "kind"> } = json as Written<HostSettingsSaved>;
  return { kind: "vims", ...settings };
}

export type ProjectHostEdit = Omit<ProjectHostAsk, "kind" | "login">;

export async function setProjectHost(project: string, host: ProjectHostEdit): Promise<ProjectHost> {
  const { status, json } = await post(`/api/projects/${project}/host`, { kind: "vims", ...host });
  if (status !== 200) throw refused(status, json);
  const { host: saved }: { host: Omit<ProjectHost, "kind"> } = json as Written<ProjectHostSaved>;
  return { kind: "vims", ...saved };
}

export async function directorThread(): Promise<DirectorThreadList> {
  const list = await get("/api/director/thread");
  if (!Array.isArray(list.entries)) throw new Error("the answer was not a thread");
  return list as DirectorThreadList;
}

export async function sendDirectorMessage(text: string): Promise<void> {
  const { status, json } = await post("/api/director/messages", { text });
  if (status !== 200) throw refused(status, json);
}

export async function within<T>(ms: number, signal: AbortSignal | undefined, ask: (signal: AbortSignal) => Promise<T>): Promise<T> {
  signal?.throwIfAborted();
  const stop = new AbortController();
  let late = false;
  const timer = setTimeout(() => {
    late = true;
    stop.abort();
  }, ms);
  const follow = () => stop.abort(signal?.reason);
  signal?.addEventListener("abort", follow, { once: true });
  try {
    return await ask(stop.signal);
  } catch (error) {
    if (late && !signal?.aborted) throw new Error(`no answer in ${ms / 1000} s`, { cause: error });
    throw error;
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener("abort", follow);
  }
}

export const WORK_WAIT_MS = 30_000;

export async function directorWork(machine: string, stamp: Stamp, signal?: AbortSignal): Promise<DirectorWorkShown> {
  const { status, json } = await within(WORK_WAIT_MS, signal, (signal) => post(`/api/machines/${encodeURIComponent(machine)}/director/work`, { stamp }, { signal }));
  if (status !== 200) throw refused(status, json);
  if (json.state !== "gone" && !(json.state === "kept" && Array.isArray(json.steps))) throw new Error("the answer was not a session's work");
  return json as DirectorWorkShown;
}

export function isOffline(error: unknown): boolean {
  return error instanceof ApiError && error.reason === "offline";
}

export function isNotCarried(error: unknown): boolean {
  return error instanceof ApiError && error.reason === "not_carried";
}
