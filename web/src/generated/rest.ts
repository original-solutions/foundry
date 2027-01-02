import type { AnswerFailure, AnswerKind, AwaySettings, CouncilAsked, CouncilPlace, CouncilSettings, CouncilVote, Day, DirectorAct, DirectorEventKind, DirectorLearning, DirectorMessageId, DirectorSettings, EpochMs, FactorySettings, FactoryStatus, GivenAnswer, HostSettings, IdentityKey, IssueKey, LessonId, MachineId, MergeQueue, Origin, Priority, ProjectFactory, ProjectHost, ProjectId, Provider, RunEvent, RunId, RunRulingFinding, ScheduleId, SessionId, Stamp, TerminalId, TrailEvent, TrailState, WorkspaceId } from "./wire";

export type AskedWhen = { "every": "day", hour: number, minute: number, } | { "every": "weekday", hour: number, minute: number, } | { "every": "week", day: Day, hour: number, minute: number, };

export type AttentionItem = { id: string, kind: AttentionKind, project: ProjectId | null, machine: MachineId, machine_name: string, what: string, title?: string, detail?: string, todo: string, terminal: TerminalId | null, issue_url: string | null, pr_url: string | null, retryable: boolean, card?: string, no_account?: boolean, };

export type AttentionKind = "machine_offline" | "session_stuck" | "session_waiting" | "session_failed" | "setup_failed" | "gateway_unhealthy" | "disk_low" | "cleanup_failed" | "placement_waiting" | "setting_overwritten" | "update_refused" | "run_stuck" | "run_needs_info" | "factory_idle" | "foreign_claim" | "gate_infra" | "claude_logged_out" | "keyboard_held" | "director_token_missing" | "app_lacks_actions" | "gateway_refuses_keys" | "static_key_in_use" | "removed_machine_not_revoked" | "scheduled_over_limit" | "webhook_failing";

export type AwaySaved = { settings: AwaySettings, };

export type Blockers = { error: string, uncommitted: Array<string>, unpushed: Array<string>, submodules: Array<string>, detached: boolean, factory_sessions: Array<SessionId>, };

export type Brief = { title: string | null, now: Step | null, said?: string, };

export type Changes = { base: string, commits: Array<Commit>, files: Array<FileChange>, };

export type Checks = "none" | "pending" | "passing" | "failing";

export type Chosen<T> = { machine: MachineId, } & T;

export type CleanupRow = { id: number, at: number, ended: number | null, project: ProjectId | null, workspace: WorkspaceId | null, name: string | null, kind: string, reason: string, state: CleanupState, bytes: number | null, tries: number, error: string | null, };

export type CleanupState = "waiting" | "failed" | "done";

export type CleanupsAnswer = { rows: Array<CleanupRow>, freed?: number, };

export type Commit = { hash: string, subject: string, };

export type ConfigGate = { commands: number, in_ci: boolean, };

export type ConfigLimit = { key: string, value: number, default: boolean, };

export type ConfigProblem = { field?: string, message: string, };

export type ConfigProposed = { url: string, number: number, };

export type CouncilDecides = { projects: Array<DecidesFor>, left?: Array<DecidesNotFor>, refused?: string, };

export type CouncilDecidesSaved = { saved: boolean, };

export type CouncilFindingState = "open" | "settled";

export type CouncilMembers = { missing?: string, newest?: CouncilQuestion, voted?: number, };

export type CouncilQuestion = { question: string, choices: Array<string>, project_name?: string, issue?: IssueKey, votes: Array<CouncilVote>, decided?: number, } & ({ "state": "asked" } | { "state": "done" } | { "state": "refused", reason: string, } | { "state": "unknown", reason: string, } | { "state": "later" });

export type CouncilReviewSeats = { missing?: string, };

export type CouncilSaved = { settings: CouncilSettings, };

export type CouncilVotes = { votes: Array<PastVote>, };

export type DecidesFor = { id: ProjectId, name: string, passed?: Array<number>, open_finding?: Array<number>, in_review?: Array<number>, };

export type DecidesNotFor = { id: ProjectId, name: string, why: string, };

export type Digest = { from: EpochMs, needs_you: Array<DigestNeed>, wedged_runs: Array<DigestRun>, wedged_slots: Array<DigestWedgedSlot>, ready: Array<DigestRun>, merged: Array<DigestRun>, merged_by_factory: Array<DigestRun>, held: Array<DigestHeld>, ended: Array<DigestRun>, scheduled: Array<DigestSlot>, };

export type DigestHeld = { project: ProjectId, project_name: string, issue: IssueKey, title: string, reason: string, };

export type DigestNeed = { item: AttentionItem, waiting_for?: string, };

export type DigestRun = { project: ProjectId, project_name: string, run: RunId, issue: IssueKey, title?: string, issue_url?: string, pr_url?: string, code?: string, reason?: string, squash?: string, };

export type DigestSlot = { schedule: ScheduleId, name: string, project?: ProjectId, project_name?: string, slot: EpochMs, machine?: MachineId, machine_name?: string, session?: SessionId, terminal?: TerminalId, end: SlotEnd, last_state?: TrailState, waiting_for?: string, code?: number, place_failed?: string, limit?: SlotLimit, fired_at?: EpochMs, started_at?: EpochMs, ended_at?: EpochMs, };

export type DigestWedgedSlot = { slot: DigestSlot, why: SlotWedged, };

export type DirectorActionLine = { act: DirectorAct, releases?: Array<string>, result?: string, council?: CouncilAsked, } & ({ "state": "asked" } | { "state": "done" } | { "state": "refused", reason: string, } | { "state": "unknown", reason: string, } | { "state": "later" });

export type DirectorConversation = { machine: MachineId, workspace: WorkspaceId, terminal: TerminalId, session: SessionId, };

export type DirectorCount = { decided: number, unchanged: number, };

export type DirectorCounts = { needs_info: DirectorCount, stuck_retry: DirectorCount, };

export type DirectorEventEntry = { stamp: Stamp, at: string, project?: ProjectId, project_name?: string, issue?: IssueKey, run?: RunId, event: DirectorEventKind, text: string, work?: MachineId, };

export type DirectorLearningAdded = { number?: number | null, };

export type DirectorLearningSaved = Record<symbol, never>;

export type DirectorLearnings = { learnings: Array<DirectorLearning>, };

export type DirectorMessageEntry = { stamp: Stamp, at: string, id: DirectorMessageId, text: string, };

export type DirectorMessageSent = { id: DirectorMessageId, };

export type DirectorProposalSaved = { saved: boolean, };

export type DirectorProposedLearning = { project: ProjectId, project_name: string, text: string, events: Array<string>, saved: boolean, };

export type DirectorReplyEntry = { stamp: Stamp, at: string, message: DirectorMessageId, asked: string, work?: MachineId, actions?: Array<DirectorActionLine>, left?: number, follow_up?: boolean, decision?: CouncilPlace, } & ({ "state": "answered", text: string, } | { "state": "failed", reason: string, } | { "state": "unknown" });

export type DirectorResponsesAsk = { needs_info?: string, stuck_retry?: string, disputed_finding?: string, };

export type DirectorSaved = { settings: DirectorSettings, };

export type DirectorStep = { "kind": "said", text: string, } | { "kind": "call", line: string, };

export type DirectorSummaryEntry = { stamp: Stamp, at: string, text: string, learnings: Array<DirectorProposedLearning>, };

export type DirectorThreadEntry = { "kind": "event" } & DirectorEventEntry | { "kind": "message" } & DirectorMessageEntry | { "kind": "reply" } & DirectorReplyEntry | { "kind": "summary" } & DirectorSummaryEntry;

export type DirectorThreadList = { entries: Array<DirectorThreadEntry>, paused: boolean, conversation?: DirectorConversation, replying?: DirectorMessageId, held?: string, };

export type DirectorWorkShown = { "state": "kept", steps: Array<DirectorStep>, } | { "state": "gone" };

export type FactoryConfig = { text: string, head: string, branch: string, errors: Array<ConfigProblem>, arbiter_set?: boolean, review_set?: boolean, limits?: Array<ConfigLimit>, merge_notes?: Array<string>, gate?: ConfigGate, review?: ReviewMode, };

export type FactoryOverview = { settings: FactorySettings, projects: Array<FactoryProject>, };

export type FactoryProject = { id: ProjectId, name: string, factory: ProjectFactory, writer: MachineId | null, status: FactoryStatus | null, };

export type FileChange = { path: string, from: string | null, status: FileStatus, added: number | null, removed: number | null, uncommitted: boolean, patch: string | null, };

export type FileStatus = "added" | "modified" | "deleted" | "renamed" | "untracked";

export type FleetSettingsSaved = { settings: FactorySettings, };

export type FollowsAsk = { login?: boolean, on?: boolean, priority?: boolean, };

export type FoundIssue = { project: string, number: number, title: string, url: string, kind: FoundKind, state: FoundState, draft?: boolean, };

export type FoundKind = "issue" | "pull_request";

export type FoundState = "open" | "closed" | "merged";

export type GivenDecision = { answers: Array<GivenAnswer>, lines: Array<string>, posted?: string, resumed: boolean, working: boolean, failed?: AnswerFailure, };

export type HeldLesson = { project_name: string | null, id: LessonId, skill: string, text: string, session: SessionId, project: ProjectId | null, at: number, exported: boolean, };

export type HostSettingsSaved = { settings: HostSettings, };

export type IssueSearch = { items: Array<FoundIssue>, skipped: Array<SkippedProject>, };

export type LessonList = { lessons: Array<HeldLesson>, };

export type MachineChoice = { id: MachineId, name: string, online: boolean, };

export type MachineLink = { online: boolean, why: string | null, ago_secs: number | null, };

export type MachineList = { me: MachineId, machines: Array<MachineChoice>, };

export type Made = { id: string, error?: string, warning?: string, };

export type Mark = { kind: StepKind, text: string, tool?: string, at: number, };

export type Measured = { at: number, size: number, free: number, worktrees: number, build_files: number, clones: number, foundry: number, other: number | null, unread: number, };

export type MergeQueueGate = { open: boolean, waits_for?: Array<string>, refused?: string, };

export type Mergeable = "mergeable" | "conflicting" | "unknown";

export type NamedSize = { name: string, bytes: number, };

export type OpenChoice = { kind: AnswerKind, text: string, needs_text: boolean, };

export type OpenDecision = { issue: IssueKey, issue_url?: string, pr: number, pr_url: string, questions: Array<OpenQuestion>, decided: Array<RunRulingFinding>, report?: string, given?: GivenDecision, cannot_post?: string, };

export type OpenQuestion = { id: string, question: string, site?: string, title?: string, reasoning?: string, objection?: string, choices: Array<OpenChoice>, lines: Array<string>, };

export type PastChoice = { provider: Provider, model: string, choice?: string, };

export type PastVote = { at: string, question: string, votes: Array<PastChoice>, };

export type PersonaView = { id: string, name: string, on: boolean, default_prompt: string, prompt: string, edited: boolean, };

export type Phase = "waiting" | "placing" | "failed";

export type Placement = { id: string, project: ProjectId, name: string, state: Phase, waiting_since: number, reasons: Array<string>, error: string | null, };

export type PlacementPreview = { pick: MachineId | null, room: { [key in MachineId]: Room }, reasons: Array<string>, };

export type PlacementWaiting = { request: string, reasons: Array<string>, warning?: string, };

export type PrState = "open" | "merged" | "closed";

export type ProjectFactoryAsk = { on: boolean, paused: boolean, login?: string, logins?: Array<string>, priority?: Priority, arbiter?: string, director?: string, merge_queue?: MergeQueue, release_manager?: boolean, machines?: Array<MachineId>, model?: string, effort?: string, builder?: string, follows?: FollowsAsk, council_gate?: string, director_responses?: DirectorResponsesAsk, };

export type ProjectFactorySaved = { factory: ProjectFactory, default_login?: string, };

export type ProjectHostAsk = { kind: string, on: boolean, paused: boolean, template: string, gate_template: string, login?: string, };

export type ProjectHostSaved = { host: ProjectHost, };

export type PromptView = { default_prompt: string, prompt: string, edited: boolean, };

export type PullFile = { path: string, added: number, removed: number, };

export type PullRequest = { number: number, title: string, url: string, state: PrState, draft: boolean, checks: Checks, review: Review, };

export type ReadyPull = { gated: boolean, pr: PullRequest, mergeable: Mergeable, base: string, added: number, removed: number, changed: number, files: Array<PullFile>, };

export type Resumed = { terminal: TerminalId, };

export type Review = "none" | "required" | "approved" | "changes_requested";

export type ReviewGateView = { built_in: boolean, built_in_refused?: string, personas: Array<PersonaView>, shared: PromptView, checker: PromptView, };

export type ReviewMode = "off" | "review-gate" | "council" | "shadow";

export type Room = { "kind": "pick" } | { "kind": "room" } | { "kind": "full", over: Array<string>, } | { "kind": "offline" } | { "kind": "paused" } | { "kind": "unknown" };

export type RunEvents = { run: RunId, events: Array<RunEvent>, };

export type RunFinding = { id: string, text: string, path?: string, line?: number, state: CouncilFindingState, };

export type RunFindings = { findings: Array<RunFinding>, council_stop?: boolean, };

export type ScheduleAsk = { project: ProjectId, base?: string, name: string, model: string, prompt: string, when: AskedWhen, zone: string, effort?: string, limit_minutes?: number, on_limit?: string, };

export type ScheduleChange = { model: string, prompt: string, when: AskedWhen, effort?: string, limit_minutes?: number, on_limit?: string, };

export type ScheduleRuns = { slots: Array<ScheduleSlot>, };

export type ScheduleSlot = { slot: EpochMs, end: SlotEnd, events: Array<SlotEvent>, transcript?: TranscriptKept, };

export type SessionStartAsk = { model: string, provider?: Provider, prompt?: string, account?: IdentityKey, try_again?: boolean, effort?: string, origin?: Origin, limit_minutes?: number, on_limit?: string, };

export type Share = { title: string, text: string, url: string, files: Array<SharedFile>, };

export type SharedFile = { name: string, type: string, size: number, };

export type Shipping = { branch: string, pushed: boolean, unpushed: number, pr: PullRequest | null, unreachable: boolean, at_head?: boolean, };

export type SignInStarted = { sign_in: string, terminal: TerminalId, };

export type SkippedProject = { project: string, reason: string, };

export type SlotEnd = "not_started" | "place_failed" | "running" | "ended" | "archived";

export type SlotEvent = { writer: MachineId, writer_name: string, at: EpochMs, event: TrailEvent, };

export type SlotLimit = "over" | "stopped" | "stop_failed";

export type SlotWedged = "stuck" | "failed" | "over_limit";

export type Step = { kind: StepKind, text: string, tool?: string, };

export type StepKind = "prompt" | "tool" | "ask" | "done";

export type StopRecorded = { stopped: boolean, already: boolean, message: string, };

export type StorageAnswer = { measured: Measured | null, workspaces: Array<StoredWorkspace>, unclaimed: Array<NamedSize>, outside: Array<NamedSize>, };

export type StoredWorkspace = { id: WorkspaceId, project: ProjectId, name: string, worktree: number | null, build_files: number | null, reason: string, large: boolean, };

export type TranscriptKept = "kept" | "gone" | "elsewhere";

export type UsageAnswer = { bucket_seconds: number, from: number, to: number, points: Array<UsagePoint>, };

export type UsagePoint = { at: number, minutes: number, cpu_mean: number, cpu_max: number, memory_mean: number, memory_max: number, };

export type Written<T> = { unreadable: boolean, } & T;
