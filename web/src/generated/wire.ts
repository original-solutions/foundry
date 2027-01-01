export type AccountId = string;

export type AccountKind = "subscription" | "api_key" | "endpoint" | "unknown";

export type AccountRecord = { id: AccountId, owner: MachineId, provider: Provider, kind?: AccountKind, identity: IdentityKey, email: string, plan?: Plan, directory: string, default_login?: boolean, status: AccountStatus, at_limit?: AtLimit, removed?: boolean, };

export type AccountSettings = { providers?: { [key in Provider]?: ProviderAccounts }, defaults?: SessionDefaults, };

export type AccountStatus = "ready" | "signed_out" | "at_limit" | "failed" | "unknown";

export type ActingAs = { "kind": "app", slug: string, text?: string, } | { "kind": "login", login: string, text?: string, };

export type AddedLens = { id: LensId, name: string, question: string, };

export type AgentCan = { can?: boolean, why?: string, account_only?: boolean, };

export type AgentHeld = { provider: Provider, version?: string, models?: Array<AgentHeldModel>, seat?: AgentCan, build?: AgentCan, signed_in?: boolean, accounts?: boolean, };

export type AgentHeldModel = { model: string, efforts?: Array<string>, };

export type AgentModel = { model: string, effort: string, };

export type AnswerFailure = { part: AnswerPart, reason: string, unanswered?: boolean, };

export type AnswerKind = "settle" | "fix";

export type AnswerPart = "post" | "resume";

export type AnswersPerIssue = number;

export type AnyRecord = { "kind": "workspace" } & Rec<Workspace> | { "kind": "terminal" } & Rec<Terminal> | { "kind": "session" } & Rec<Session> | { "kind": "machine_sample" } & Rec<MachineSample>;

export type ArchiveRefused = { workspace: WorkspaceId, reason: string, };

export type AtLimit = { session: SessionId, name: string, };

export type AwayKind = "session_waiting" | "session_stuck" | "session_failed" | "run_stuck" | "run_needs_info" | "scheduled_over_limit";

export type AwaySettings = { digest_at: string, zone: string, notify: Array<AwayKind>, };

export type Bytes = number;

export type Capabilities = { machine_settings: boolean, hosts: boolean, start_choices?: boolean, council_settle?: boolean, };

export type CheckSecret = { name: string, set?: boolean, };

export type ClaudeCode = { version?: string, };

export type CliUpdate = { provider: Provider, installed: string, latest: string, running?: boolean, failed?: string, };

export type CloseReason = "duplicate" | "replaced" | "not_needed" | "other";

export type CompactAt = number;

export type ConnectionId = string;

export type CouncilGate = "advises" | "decides" | "off";

export type CouncilLens = "correctness" | "shipping_risk" | "intent" | "unknown" | `${string}-${string}`;

export type CouncilRole = "advises" | "decides" | "unknown";

export type CouncilSeat = { model?: string, effort?: string, codex?: AgentModel, agent?: SeatAgent, account?: IdentityKey, };

export type CouncilSettings = { correctness?: CouncilSeat, shipping_risk?: CouncilSeat, intent?: CouncilSeat, seats?: Array<LensSeat>, members?: Array<CouncilSeat>, lenses?: Array<AddedLens>, gate?: CouncilGate, };

export type Day = "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun";

export type DaysKept = number;

export type DirectorAct = { "do": "retry", run: RunId, } | { "do": "resume", run: RunId, message?: string, } | { "do": "answer", run: RunId, text?: string, answers?: Array<GivenAnswer>, } | { "do": "stop", run: RunId, } | { "do": "label", repo: string, issue: IssueKey, label: string, } | { "do": "comment", repo: string, issue: IssueKey, text: string, } | { "do": "close", repo: string, issue: IssueKey, reason: CloseReason, other?: string, why?: string, } | { "do": "message", session: SessionId, text: string, answer?: boolean, } | { "do": "queue_note", repo: string, note: string, } | { "do": "not_taken", name: string, reason: string, } | { "do": "unknown" };

export type DirectorAction = { message: DirectorMessageId, reply: Stamp, index: number, at: string, act: DirectorAct, before?: string, releases?: Array<string>, result?: string, } & ({ "state": "asked" } | { "state": "done" } | { "state": "refused", reason: string, } | { "state": "unknown", reason: string, } | { "state": "later" });

export type DirectorEvent = { place: Stamp, at: string, project?: ProjectId, issue?: IssueKey, run?: RunId, event: DirectorEventKind, text: string, work?: DirectorWork, };

export type DirectorEventKind = { "kind": "draft_made" } | { "kind": "draft_edited" } | { "kind": "draft_sent" } | { "kind": "draft_left" } | { "kind": "draft_refused" } | { "kind": "ruling_asked" } | { "kind": "ruling_saved" } | { "kind": "ruling_ended", answer?: RulingEnd, } | { "kind": "conversation_rebuilt", reason: string, } | { "kind": "unknown" };

export type DirectorLearning = { number: number, text: string, };

export type DirectorMessage = { id: DirectorMessageId, place: Stamp, at: string, text: string, };

export type DirectorMessageId = string;

export type DirectorQuote = { event: Stamp, text: string, };

export type DirectorReply = { message: DirectorMessageId, place: Stamp, at: string, work?: DirectorWork, actions?: Array<DirectorAct>, left?: number, follow_up?: boolean, } & ({ "state": "answered", text: string, } | { "state": "failed", reason: string, } | { "state": "unknown" });

export type DirectorResponses = { needs_info?: ProjectNeedsInfo, stuck_retry?: StuckRetryMode, disputed_finding?: DisputedFindingMode, };

export type DirectorSaved = { summary: Stamp, proposal: number, };

export type DirectorSettings = { needs_info: NeedsInfoMode, stuck_retry: StuckRetryMode, answers_per_issue: AnswersPerIssue, paused: boolean, disputed_finding?: DisputedFindingMode, compact_at?: CompactAt, days_kept?: DaysKept, };

export type DirectorSummary = { place: Stamp, at: string, text: string, learnings?: Array<ProposedLearning>, covers?: Array<Stamp>, };

export type DirectorWork = { machine: MachineId, transcript: string, turn?: DirectorMessageId, };

export type DisputedFindingMode = "rule" | "off";

export type EditId = string;

export type EpochMs = number;

export type FactorySettings = { paused: boolean, poll_seconds: number, feedback_seconds: number, max_runs: number, max_gates: number, model: string, effort: string, pool?: PoolMode, codex?: AgentModel, project_defaults?: ProjectDefaults, };

export type FactoryStatus = { project: ProjectId, pass: number, holds: boolean, generation: number, not_holding: NotHolding | null, idle: string | null, owner_ignored: boolean, ready: Array<WithParts<Waiting>>, feedback_waiting: Array<WithParts<Waiting>>, runs: Array<WithParts<LiveRun>>, held_up: Array<WithParts<HeldUp>>, gate_infra: Array<RunId>, finished: Array<WithParts<FinishedRun>>, foreign: Array<ForeignClaim>, to_remove?: Array<HostWorkspace>, credential: ActingAs | null, pool?: PoolLine, typical_minutes?: number, typical_build_minutes?: number, typical_ready_minutes?: number, unreadable?: Array<RunId>, gate_infra_detail?: Array<GateInfraDetail>, director_token_missing?: Array<RunId>, queue?: QueueLine, app_to_install?: string, council?: CouncilRole, config_unread?: boolean, runs_unlisted?: boolean, config_missing?: boolean, };

export type FinishedRun = { run: RunId, title: string, outcome: RunOutcome, pr_end: PrEnd | null, pr_url: string | null, };

export type Follows = { login: boolean, on: boolean, priority: boolean, };

export type ForeignClaim = { issue: IssueKey, title: string, state: string, };

export type GateInfraDetail = { run: RunId, reason: string, failures: number, passes_left: number, };

export type GatewayKeys = { key: boolean, management: boolean, url?: GatewayUrlSource, };

export type GatewayUrlSource = "stored" | "install" | "none";

export type GivenAnswer = { id: string, kind: AnswerKind, text: string, };

export type HeldAnswer = { text: string, citations?: Array<HeldCitation>, learnings?: Array<HeldLearning>, };

export type HeldCheck = { name: string, version: string, digest: string, minutes: number, network?: boolean, secrets?: Array<CheckSecret>, };

export type HeldCitation = { "kind": "learning", number: number, } | { "kind": "read", path: string, } | { "kind": "issue" } | { "kind": "unknown" };

export type HeldDraft = { kind: HeldDraftKind, state: string, reason?: string, machine?: string, questions?: string, answer?: HeldAnswer, retry?: HeldRetry, decision?: string, comment?: string, version?: number, };

export type HeldDraftKind = "needs_info" | "stuck_retry" | "unknown";

export type HeldLearning = { number: number, text: string, };

export type HeldResume = { state: HeldResumeState, version: number, };

export type HeldResumeState = "starting" | "failed" | "unknown";

export type HeldRetry = { reason: string, checks?: Array<string>, commit?: string, };

export type HeldScript = { digest: string, manifest: ScriptManifest, secrets?: Array<CheckSecret>, };

export type HeldUp = { run: RunId, kind: HeldUpKind, reason: string, workspaces: Array<WorkspaceId>, pr_url: string | null, sessions: Array<SessionId>, retryable: boolean, approved_at: string | null, machine: string | null, held_since?: number, title?: string, code?: string, draft?: HeldDraft, resume?: HeldResume, decision?: RunDecision, };

export type HeldUpKind = "stuck" | "needs_info";

export type Hex = string;

export type HostKind = "vims";

export type HostSession = { session: SessionId, generation: number, owner: MachineId, workspace: WorkspaceId, project: ProjectId, task: SessionTask, state: SessionState, since?: number, offset: number, prompts: number, steps: SessionSteps, sent?: number, acted?: number, keyboard: Keyboard, open?: OpenMessage, power: Power, pane?: number, stop_pending?: boolean, prompt_unconfirmed?: boolean, fresh_resume?: boolean, failure?: string, attempts?: { [key in string]: number }, };

export type HostSettings = { "kind": "vims" } & VimsSettings;

export type HostWorkspace = { kind: HostKind, run: RunId, name: string, waits_on?: string, on_host?: OnHost, };

export type Hour = number;

export type HubSkill = { name: string, description: string, alias?: string, };

export type IdentityKey = string;

export type IssueKey = number | string;

export type IssueRef = { repo?: string, number: IssueKey, };

export type Keyboard = { "holder": "factory" } | { "holder": "person" } | { "holder": "handing_back", target: number, };

export type KeysMode = "issued" | "issued_or_static" | "static";

export type Learning = { text: string, };

export type LensId = string;

export type LensSeat = { lens: CouncilLens, model?: string, effort?: string, codex?: AgentModel, agent?: SeatAgent, account?: IdentityKey, };

export type Lesson = { id: LessonId, skill: string, text: string, session: SessionId, project: ProjectId | null, at: number, exported: boolean, };

export type LessonId = string;

export type Limits = { max_sessions: number, max_load_per_core: number, min_free_disk: Bytes, };

export type LiveRun = { run: RunId, title: string, step: string, machine: MachineId, gate_retries_used: number, minutes_used: number, workspaces: Array<WorkspaceId>, sessions: Array<SessionId>, holds_slot: boolean, holds_gate: boolean, relaunching: boolean, host?: RunOnHost, gating?: boolean, pr_url?: string, claimed_at?: number, built_at?: number, gate_at?: number, activity?: RunActivity, activity_since?: number, ruling?: RunRuling, decision?: RunDecision, note?: string, limits_minutes?: number, stop_requested?: boolean, gate_machine?: MachineId, conflict?: boolean, merge_note?: string, merge_blocked?: string, gate_attempt?: number, queue?: RunQueue, };

export type Machine = { id: MachineId, name: string, address: string, key: Hex, };

export type MachineHeld = { logins: Array<string>, skill: boolean, default: string | null, gateway: GatewayKeys | null, vims: boolean | null, review?: boolean, notify_webhook?: boolean, session_keys?: SessionKeys, hub?: Array<HubSkill>, skipped?: Array<string>, claude?: ClaudeCode, claude_unnamed?: boolean, writes_lessons?: boolean, agents?: Array<AgentHeld>, unread_agents?: Array<Provider>, sandbox?: boolean, sandbox_reason?: string, unheard?: Array<ProjectId>, cli_updates?: Array<CliUpdate>, trackers?: Array<ProjectId>, checks?: Array<HeldCheck>, checks_unable?: string, scripts?: Array<HeldScript>, };

export type MachineId = string;

export type MachineSample = { load_per_core: number, free_memory: Bytes, free_disk: Bytes, sessions: number, update_refused: string | null, version: string | null, update_ready: string | null, archive_refused?: Array<ArchiveRefused>, cleanup_failed?: number, compiles_waiting?: number, longest_wait_secs?: number, };

export type MachineStatus = "online" | "offline" | "unknown";

export type ManualWorkspace = { workspace: WorkspaceId, owner: MachineId, vims_id?: string, name: string, project: ProjectId, branch: string, source: string, vcpu?: number, power: Power, created?: string, setup_failed?: boolean, removal_asked?: boolean, removed?: boolean, };

export type MergeQueue = "press" | "auto" | "off";

export type Minute = number;

export type NeedsInfoMode = "draft" | "off";

export type NotHolding = { "kind": "no_token", login: string, } | { "kind": "held_by", machine: MachineId, generation: number, };

export type OnHost = { name: string, role: string, vcpu?: number, power: Power, created?: string, };

export type OnLimit = "stop" | "notify";

export type OpenMessage = { n: number, ended: boolean, };

export type Origin = { "kind": "scheduled", schedule: ScheduleId, slot: EpochMs, } | { "kind": "unknown" };

export type Overwritten = { kept: SettingValue | null, lost: SettingValue | null, lost_stamp: Stamp, };

export type PersonaEdit = { on?: boolean, prompt?: PromptText, };

export type Plan = { subscription?: string, tier?: string, };

export type PoolLine = { state: PoolState, horizon?: string, reason?: string, };

export type PoolMode = "defer_bulk" | "ignore";

export type PoolState = "free" | "spent" | "no_accounts" | "unknown";

export type Power = "running" | "paused" | "asleep" | "stopped" | "unknown";

export type PrEnd = "merged" | "closed";

export type Priority = "high" | "normal" | "low";

export type Project = { id: ProjectId, name: string, repo: string, login?: string, };

export type ProjectDefaults = { login: string, on: boolean, priority: Priority, };

export type ProjectFactory = { on: boolean, logins: Array<string>, login?: string, paused: boolean, priority: Priority, arbiter?: string, director?: string, machines?: Array<MachineId>, merge_queue?: MergeQueue, release_manager?: boolean, model?: string, effort?: string, builder?: string, follows?: Follows, tracker?: TrackerConnection, council_gate?: CouncilGate, director_responses?: DirectorResponses, };

export type ProjectHost = { on: boolean, paused: boolean, login: string, } & ({ "kind": "vims" } & VimsOptions);

export type ProjectId = string;

export type ProjectNeedsInfo = "draft" | "off";

export type ProjectQueue = { merge_queue: MergeQueue, release_manager: boolean, };

export type PromptText = string;

export type ProposedLearning = { project: ProjectId, text: string, quotes?: Array<DirectorQuote>, };

export type Provider = "claude" | "codex" | "antigravity" | "grok" | "unknown";

export type ProviderAccounts = { order?: Array<IdentityKey>, disabled?: Array<IdentityKey>, removed?: Array<IdentityKey>, returned?: { [key in IdentityKey]: Returned }, };

export type QueueHold = { key: string, text: string, };

export type QueueLine = { line?: string, try_again?: boolean, };

export type ReAddId = string;

export type Rec<T> = { owner: MachineId, version: number, deleted: boolean, body: T, };

export type Returned = { re_add?: ReAddId, stamp: Stamp, vouched?: Stamp, };

export type ReviewGateSettings = { built_in?: boolean, personas?: { [key in string]: PersonaEdit }, shared?: PromptText, checker?: PromptText, };

export type ReviewOutcome = "finished" | "incomplete" | "unknown";

export type ReviewSession = { pull_request?: number, round: number, persona: string, head: string, outcome?: ReviewOutcome, };

export type RulingEnd = "before_post" | "posting" | "finished" | "unknown";

export type RunActivity = "setting_up" | "building" | "gate_running" | "gate_slot" | "gate_session" | "checks" | "reviewing" | "sending_back" | "ruling" | "finishing" | "backing_off" | "archiving" | "waiting_on_machine" | "waiting_for_turn" | "waiting_for_director_token" | "unknown";

export type RunAnswer = { kind: string, text: string, by: string, };

export type RunChoice = { kind: string, text: string, };

export type RunDecision = { pr_url: string, questions: Array<RunQuestion>, decided?: Array<RunRulingFinding>, };

export type RunEvent = { run: RunId, generation: number, ts: string, ms: number, event: string, data: Record<string, unknown>, cause?: Record<string, unknown>, };

export type RunId = string;

export type RunOnHost = { kind: HostKind, workspace: string, unreachable: boolean, waits_on?: string, power?: Power, workspaces?: Array<OnHost>, };

export type RunOutcome = "pr-open" | "stuck" | "needs-info";

export type RunParts = { owner: string, repo: string, issue: IssueKey, attempt: number, };

export type RunQuestion = { id: string, question: string, choices: Array<RunChoice>, answer?: RunAnswer, };

export type RunQueue = { state: RunQueueState, head: string, place?: number, why?: string, next?: boolean, holds?: Array<QueueHold>, };

export type RunQueueState = "testing" | "waiting" | "person" | "out" | "unknown";

export type RunRuling = { k: number, ids: Array<string>, machine: string, workspace: string, login?: string, findings?: Array<RunRulingFinding>, comment?: string, could_not_rule?: boolean, };

export type RunRulingFinding = { id: string, ruling: string, reason: string, };

export type Schedule = { id: ScheduleId, project: ProjectId, base: string, name: string, model: string, prompt: string, when: When, zone: string, paused: boolean, armed: EpochMs, fired: EpochMs | null, effort?: string, limit_minutes?: number, on_limit?: OnLimit, limit_stamp?: Stamp, };

export type ScheduleId = string;

export type ScriptAction = { id: string, label: string, confirm?: string, };

export type ScriptLink = { label: string, url: string, };

export type ScriptManifest = { kind: string, contract: number, name: string, version: string, about?: string, run: Array<string>, minutes: number, events?: Array<string>, actions?: Array<ScriptAction>, link?: ScriptLink, settings?: Array<ScriptSetting>, secrets?: Array<string>, };

export type ScriptSetting = { id: string, label: string, help?: string, section?: string, per_project?: boolean, } & ({ "type": "switch", default: boolean, } | { "type": "choice", options: Array<string>, default: string, } | { "type": "number", min: number, max: number, unit?: string, default: number, } | { "type": "text", default: string, } | { "type": "unknown" });

export type SeatAgent = { provider: Provider, model: string, effort?: string, };

export type Session = { id: SessionId, workspace: WorkspaceId, terminal: TerminalId, model: string, ran_model?: string, state: SessionState, name: string | null, since: number | null, folder?: string, conversation?: string, transcript?: string, resumed_from?: SessionId, account?: SessionAccount, run?: RunId, origin?: Origin, provider?: Provider, director_thread?: boolean, cut_off?: boolean, review?: ReviewSession, };

export type SessionAccount = { identity: IdentityKey, directory: string, past_gateway?: boolean, };

export type SessionDefaults = { provider: string, model: string, effort: string, };

export type SessionId = string;

export type SessionKeys = { mode: KeysMode, epoch?: number, refused?: string, };

export type SessionState = "starting" | "working" | "waiting_for_you" | "idle" | "finished" | "failed" | "stuck" | "unreachable";

export type SessionSteps = { launch: number, capture: number, kill: number, wake: number, };

export type SessionTask = { "kind": "manual" } | { "kind": "factory", run: RunId, };

export type SettingKey = string;

export type SettingValue = { "setting": "machine", "value": Machine } | { "setting": "priority", "value": Array<MachineId> } | { "setting": "project", "value": Project } | { "setting": "limits", "value": Limits } | { "setting": "factory", "value": FactorySettings } | { "setting": "project_factory", "value": ProjectFactory } | { "setting": "host", "value": HostSettings } | { "setting": "project_host", "value": ProjectHost } | { "setting": "schedule", "value": Schedule } | { "setting": "skill", "value": Skill } | { "setting": "lesson", "value": Lesson } | { "setting": "account_order", "value": Array<IdentityKey> } | { "setting": "account_disabled", "value": Array<IdentityKey> } | { "setting": "account_removed", "value": Array<IdentityKey> } | { "setting": "account_defaults", "value": SessionDefaults } | { "setting": "director", "value": DirectorSettings } | { "setting": "learning", "value": Learning } | { "setting": "paused" } | { "setting": "council", "value": CouncilSettings } | { "setting": "away", "value": AwaySettings } | { "setting": "project_queue", "value": ProjectQueue } | { "setting": "dismissed" } | { "setting": "review_gate", "value": ReviewGateSettings };

export type SharedSettings = { seq: number, machines: Array<Machine>, priority: Array<MachineId>, projects: Array<Project>, limits: { [key in MachineId]: Limits }, stamps: { [key in StampKey]?: Stamp }, seen: { [key in MachineId]: number }, overwritten: { [key in SettingKey]?: Overwritten }, numbered: { [key in EditId]: Stamp }, factory?: FactorySettings, pool_stamp?: Stamp, defaults_stamp?: Stamp, defaults_origin?: Stamp, project_factory?: { [key in ProjectId]: ProjectFactory }, own_stamps?: { [key in ProjectId]: Stamp }, tracker_stamps?: { [key in ProjectId]: Stamp }, director_stamps?: { [key in ProjectId]: Stamp }, factory_seen?: { [key in MachineId]: number }, host?: { [key in HostKind]?: HostSettings }, project_host?: { [key in ProjectId]: ProjectHost }, host_seen?: { [key in MachineId]: number }, schedules?: { [key in ScheduleId]: Schedule }, schedule_seen?: { [key in MachineId]: number }, skills?: { [key in SkillId]: Skill }, skill_seen?: { [key in MachineId]: number }, lessons?: { [key in LessonId]: Lesson }, lesson_seen?: { [key in MachineId]: number }, accounts?: AccountSettings, account_seen?: { [key in MachineId]: number }, director?: DirectorSettings, director_seen?: { [key in MachineId]: number }, learnings?: { [key in ProjectId]: { [key in number]: Learning } }, learning_seen?: { [key in MachineId]: number }, paused?: Array<MachineId>, pause_seen?: { [key in MachineId]: number }, council?: CouncilSettings, council_seen?: { [key in MachineId]: number }, away?: AwaySettings, away_seen?: { [key in MachineId]: number }, codex_seen?: { [key in MachineId]: number }, queue_seen?: { [key in MachineId]: number }, dismissed?: Array<string>, dismissed_seen?: { [key in MachineId]: number }, fleet_limits?: Limits, fleet_limits_seen?: { [key in MachineId]: number }, review_gate?: ReviewGateSettings, review_gate_seen?: { [key in MachineId]: number }, };

export type Skill = { id: SkillId, name: string, description: string, digest: string, size: number, files: number, };

export type SkillId = string;

export type Stamp = { seq: number, by: MachineId, };

export type StampKey = string;

export type StuckRetryMode = "draft" | "send" | "off";

export type Terminal = { id: TerminalId, workspace: WorkspaceId, state: TerminalState, exit_code: number | null, };

export type TerminalId = string;

export type TerminalState = "running" | "exited" | "unreachable";

export type Tickets = { "whose": "me" } | { "whose": "people", people: Array<TrackerPerson>, } | { "whose": "everyone" } | { "whose": "unknown" };

export type TrackerConnection = { address: string, scope: TrackerScope, prefix?: string, id: ConnectionId, person: TrackerPerson, tickets?: Tickets, };

export type TrackerPerson = { id: string, name: string, };

export type TrackerScope = { id: string, name: string, };

export type TrailEvent = { "event": "fired", name: string, } | { "event": "placed", machine: MachineId, workspace: WorkspaceId, } | { "event": "place_failed", reason: string, } | { "event": "started", session: SessionId, limit_minutes: number, on_limit: OnLimit, } | { "event": "first_prompt", transcript?: string, } | { "event": "prompted" } | { "event": "state", to: TrailState, waiting_for?: string, } | { "event": "over_limit", action: OnLimit, limit_minutes: number, } | { "event": "limit_done", action: OnLimit, } | { "event": "stop_failed" } | { "event": "ended", code?: number, } | { "event": "archived" } | { "event": "unknown" };

export type TrailState = "working" | "idle" | "waiting_for_you" | "stuck" | "failed" | "unknown";

export type UiMessage = { "type": "state", protocol: number, records: Array<AnyRecord>, settings: SharedSettings, online?: Array<MachineId>, held?: { [key in MachineId]: MachineHeld }, protocols?: { [key in MachineId]: number }, status?: { [key in MachineId]: MachineStatus }, acting?: MachineId, capabilities?: { [key in MachineId]: Capabilities }, accounts?: Array<AccountRecord>, hosts_withheld?: boolean, } | { "type": "record", protocol: number, record: AnyRecord, } | { "type": "settings", protocol: number, settings: SharedSettings, acting?: MachineId, } | { "type": "factory_status", protocol: number, status: FactoryStatus, } | { "type": "held", protocol: number, machine: MachineId, held: MachineHeld, } | { "type": "host_records", protocol: number, sessions: Array<HostSession>, workspaces: Array<ManualWorkspace>, };

export type UnendedRun = { run: RunId, step: string, };

export type VimsOptions = { template: string, gate_template: string, };

export type VimsSettings = { login: string, vcpu_limit: number, relay?: boolean, };

export type Waiting = { issue: IssueKey, title: string, reason: string, run: RunId | null, high_priority?: boolean, postponed?: boolean, blocked_by?: Array<IssueRef>, blockers_read?: boolean, director?: WaitingDirector, };

export type WaitingDirector = "answered" | "retried" | "unknown";

export type When = { "every": "day", hour: Hour, minute: Minute, } | { "every": "weekday", hour: Hour, minute: Minute, } | { "every": "week", day: Day, hour: Hour, minute: Minute, };

export type WithParts<T> = { parts?: RunParts, } & T;

export type Workspace = { id: WorkspaceId, project: ProjectId, name: string, branch: string, base: string, setup: TerminalId | null, };

export type WorkspaceId = string;
