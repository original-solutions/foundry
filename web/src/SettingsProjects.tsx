import { useMutation, useMutationState, useQuery, useQueryClient, type MutationState } from "@tanstack/react-query";
import { Link, useLocation, useNavigate } from "@tanstack/react-router";
import { Popover } from "radix-ui";
import { Fragment, useEffect, useId, useRef, useState, type FC, type FormEvent, type ReactNode, type Ref } from "react";
import { ApiError, factoryOverview, get, post, refused as refusedBy, refusedField, saveFactorySettings, type FactoryStatus, type Priority, type UnendedRun, type Project, type ProjectFactory, type ProjectHost, type RunParts } from "./api";
import { useComposerDrafts } from "./composerDraft";
import { coverage } from "./coverage";
import { PrLink } from "./FactoryMark";
import { Issue, RunPlace, RunWorkspace, WorkspaceLink } from "./FactoryRun";
import { FACTORY_OFF, factoryKey, keepAnswer, prNumber, runParts, stillKept, useProjectFactory, type KeptAnswer } from "./factory";
import { machineName, type MachineView } from "./fleet";
import { CODEX_OPEN, DIRECTOR_MODEL, FACTORY_DEFAULTS } from "./generated/limits";
import type { ConfigLimit, ConfigProblem, ConfigProposed, FactoryConfig, MergeQueueGate } from "./generated/rest";
import type { FactorySettings, MergeQueue } from "./generated/wire";
import { codexSent, codexTexts } from "./factoryFields";
import { readFactory, type Shown } from "./factoryReadout";
import { ModelPicker } from "./ModelPicker";
import { ChevronIcon, InfoIcon } from "./accountIcons";
import { EffortPicker } from "./EffortPicker";
import { button, dangerButton, field, inlineField, Modal, primaryButton } from "./Modal";
import { integrationOf, onGithub } from "./integrations";
import { projectSpot, readProject } from "./landing";
import { localTimes } from "./localTimes";
import { addProject, factoryReads, factoryRefusalField, factorySwitch, hostRefusalField, overflowReads, overflowSwitch, newId, parseLogins, pausedHostBlocks, sameLogins, saveProjectFactory, saveProjectHost, showLogins, useRemoval, useRenaming, type HostField, type Removal, type Renaming } from "./projectApi";
import { diff, type Change, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { LockedReason } from "./SettingsFactory";
import { TodoLine } from "./SettingsFactoryStatus";
import { changeMark, Page, pageAction, Row, type PageProps } from "./SettingsRow";
import { BranchIcon } from "./SplitTasks";
import { Switch } from "./Switch";

type Values = Record<string, boolean | string>;

const keyOn = (id: string) => `${id}:on`;
const keyLogins = (id: string) => `${id}:logins`;
const keyPriority = (id: string) => `${id}:priority`;
const keyDirector = (id: string) => `${id}:director`;
const keyMachines = (id: string) => `${id}:machines`;
const keyModel = (id: string) => `${id}:model`;
const keyEffort = (id: string) => `${id}:effort`;
const FLEET_MODEL = "fleet:model";
const FLEET_EFFORT = "fleet:effort";
const FLEET_LOGIN = "fleet:login";
const FLEET_ON = "fleet:on";
const FLEET_PRIORITY = "fleet:priority";
const fleetKeys = [FLEET_MODEL, FLEET_EFFORT, FLEET_LOGIN, FLEET_ON, FLEET_PRIORITY];

const SETTINGS = ["login", "on", "priority", "model", "effort"] as const;
type Setting = (typeof SETTINGS)[number];
const COLUMNS: Setting[] = ["on", "priority", "model", "effort"];
interface Defaults {
  login: string;
  on: boolean;
  priority: Priority;
  model: string;
  effort: string;
}
type Followed = "login" | "on" | "priority";
const FOLLOWED: Followed[] = ["login", "on", "priority"];
const keyFollows = (id: string, setting: Followed) => `${id}:follows_${setting}`;
const followed = (setting: Setting): setting is Followed => setting === "login" || setting === "on" || setting === "priority";
const settingKey: Record<Setting, (id: string) => string> = { login: keyLogins, on: keyOn, priority: keyPriority, model: keyModel, effort: keyEffort };
const fleetKeyOf: Record<Setting, string> = { login: FLEET_LOGIN, on: FLEET_ON, priority: FLEET_PRIORITY, model: FLEET_MODEL, effort: FLEET_EFFORT };
const SETTING_LABEL: Record<Setting, string> = { login: "GitHub login", on: "Factory", priority: "Priority", model: "Model", effort: "Effort" };
const SETTING_HELP: Record<Setting, string> = {
  login: "The account the factory works on this repo as.",
  on: "Let the factory claim new issues here.",
  priority: "High gets about twice the share of Normal.",
  model: "The model a new run starts with.",
  effort: "The effort a new run starts with.",
};
const FOLLOWING = "follows All projects";
const ON_OPTIONS = [
  { value: "true", label: "Enabled" },
  { value: "false", label: "Disabled" },
];


function followValue(setting: Setting, d: Defaults): string {
  if (setting === "model" || setting === "effort") return "";
  return String(d[setting]);
}

function settingText(setting: Setting, value: string, d?: Defaults): string {
  if (setting === "on") return value === "true" ? "Enabled" : "Disabled";
  if (setting === "priority") return PRIORITIES.find((o) => o.value === value)?.label ?? value;
  if (value === "" && d) return String(d[setting]) || "None";
  return value || "None";
}


const withValue = (offered: readonly string[], value: string) => [...offered, ...(value && !offered.includes(value) ? [value] : [])].map((v) => ({ value: v, label: v }));

const loginChoices = (held: readonly string[], value: string) => (value === "" ? [{ value: "", label: "None" }, ...withValue(held, value)] : withValue(held, value));

const inWords = (setting: Setting) => (setting === "login" ? SETTING_LABEL.login : SETTING_LABEL[setting].toLowerCase());

function heldLogins(held: PageProps["state"]["held"], machines: MachineView[]): string[] {
  const listed = new Set(machines.map((m) => m.id));
  return [...new Set(Object.entries(held).flatMap(([id, h]) => (listed.has(id) ? h.logins : [])))].sort();
}

function commonLogin(factories: ProjectFactory[]): string {
  const counted = new Map<string, { login: string; count: number }>();
  for (const f of factories.filter(factoryReads)) {
    const listed = f.logins.filter((login, i) => f.logins.findIndex((other) => sameLogins([other], [login])) === i);
    for (const login of listed) {
      const key = login.toLowerCase();
      const found = counted.get(key) ?? { login, count: 0 };
      counted.set(key, { ...found, count: found.count + 1 });
    }
  }
  return [...counted.values()].sort((a, b) => b.count - a.count)[0]?.login ?? "";
}

function commonlyOn(factories: ProjectFactory[]): boolean {
  const on = factories.filter(factoryReads).length;
  return on > 0 && on * 2 >= factories.length;
}
const keyMergeQueue = (id: string) => `${id}:merge_queue`;
const keyReleaseManager = (id: string) => `${id}:release_manager`;
const keyVims = (id: string) => `${id}:vims`;
const keyTemplate = (id: string) => `${id}:template`;
const keyGate = (id: string) => `${id}:gate`;

const hostRefusalKey: Record<Exclude<HostField, "login">, (id: string) => string> = { gate: keyGate, template: keyTemplate, fleet: keyOn, vims: keyVims, paused: keyVims };

interface ProjectRefusal extends Refusal {
  vimsLogin?: true;
  runs?: UnendedRun[];
}

const queueKeys = (id: string) => [keyMergeQueue(id), keyReleaseManager(id)];
const followKeys = (id: string) => FOLLOWED.map((setting) => keyFollows(id, setting));
const factoryKeys = (id: string) => [keyOn(id), keyLogins(id), keyPriority(id), keyDirector(id), keyMachines(id), keyModel(id), keyEffort(id), ...followKeys(id), ...queueKeys(id)];
const hostKeys = (id: string) => [keyVims(id), keyTemplate(id), keyGate(id)];

function reviewLines(changes: Change[], projects: Project[], followers: (setting: Setting) => number): Change[] {
  const folded = new Map<string, Change>();
  for (const p of projects)
    for (const setting of FOLLOWED) {
      const follow = changes.find((c) => c.key === keyFollows(p.id, setting));
      if (follow && changes.some((c) => c.key === settingKey[setting](p.id))) folded.set(settingKey[setting](p.id), follow);
    }
  const dropped = new Set([...folded.values()].map((c) => c.key));
  return changes
    .filter((c) => !dropped.has(c.key))
    .map((c) => {
      const setting = SETTINGS.find((s) => fleetKeyOf[s] === c.key);
      if (setting) {
        const n = followers(setting);
        return { ...c, label: `${c.label} (${n === 1 ? "1 project follows" : `${n} projects follow`})` };
      }
      return folded.get(c.key)?.after === FOLLOWING ? { ...c, after: `${c.after} (All projects)` } : c;
    });
}

interface HostView {
  on: boolean;
  paused: boolean;
  login: string;
  template: string;
  gate_template: string;
}
const hostView = (h: ProjectHost | undefined): HostView => ({ on: h?.on === true, paused: h?.paused === true, login: h?.login ?? "", template: h?.template ?? "", gate_template: h?.gate_template ?? "" });

const HELP = {
  director:
    "Only for rulings on review-gate findings: the GitHub login the Director posts them under. Answers and retries need no login. It needs write access to the repo. It must not be one of the project's GitHub logins or an instructor.",
  machines: "Only these machines build this project and run its gate. When none of them can take an issue, it waits, and it does not overflow to Vims. A run already going keeps its machine.",
};
const rail = "relative before:pointer-events-none before:absolute before:inset-y-0 before:left-1/2 before:w-px before:bg-(--set-accent-text)/40";
const overrideBox = "h-10 w-full rounded-lg border border-(--set-accent-text)/50 bg-(--set-accent-wash) text-sm font-medium text-(--set-accent-text)";
const overridePick = `${overrideBox} pr-9 pl-3 disabled:opacity-50`;
const sideButton = "inline-flex h-10 w-40 @max-xl:w-auto items-center justify-between gap-2 rounded-lg border border-(--set-border) bg-(--set-card) px-4 text-sm text-(--set-text) hover:bg-(--set-raised) disabled:opacity-50";

function ResetIcon() {
  return (
    <svg aria-hidden width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" className="shrink-0 text-(--set-muted)">
      <path d="M3 8a5 5 0 1 0 1.5-3.6M3 2.5v2.5h2.5" />
    </svg>
  );
}

const defaultBox = "h-10 w-full rounded-lg border border-(--set-border) bg-(--set-card) text-sm text-(--set-text)";
const defaultPick = `flex ${defaultBox} items-center gap-2 pr-9 pl-3 disabled:opacity-50`;

const branchIcon = <BranchIcon className="size-3.5 shrink-0 text-(--set-accent-text)" />;

function StackIcon() {
  return (
    <svg aria-hidden width="20" height="20" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" className="text-(--set-accent-text)">
      <path d="M10 2.5 17.5 6.5 10 10.5 2.5 6.5Z" />
      <path d="m2.5 10 7.5 4 7.5-4" />
      <path d="m2.5 13.5 7.5 4 7.5-4" />
    </svg>
  );
}

function Mark({ shown }: { shown: string }) {
  if (shown === "")
    return <span aria-hidden className="relative z-10 inline-block size-4 rounded-full border-2 border-(--set-accent-text) bg-(--set-card)" />;
  return (
    <span className="relative z-10 inline-flex items-center gap-1.5 rounded-md border border-(--set-accent-text)/50 bg-(--set-card) px-2.5 py-1.5 text-[13px] font-semibold text-(--set-accent-text)">
      {branchIcon}
      <span className="min-w-0 break-words">{shown}</span>
    </span>
  );
}

function ProjectTag({ name }: { name: string }) {
  const words = name.split(/[\s_-]+/).filter((w) => w !== "");
  const tag = (words.length > 1 ? words.slice(0, 2).map((w) => w[0]) : [...(words[0] ?? "")].slice(0, 2)).join("").toUpperCase();
  return (
    <span aria-hidden className="grid h-5 min-w-6 shrink-0 place-items-center rounded bg-(--set-raised) px-1 font-flow-mono text-[10px] font-semibold text-(--set-muted)">
      {tag}
    </span>
  );
}

function statusWords(status: FactoryStatus | undefined): { line: string; busy: boolean } {
  if (!status) return { line: "no status yet", busy: false };
  const building = status.runs.filter((r) => r.holds_slot && !r.holds_gate).length;
  const gating = status.runs.filter((r) => r.holds_gate).length;
  const ready = status.ready.length;
  const parts = [building > 0 && `${building} building`, gating > 0 && `${gating} in the gate`, ready > 0 && `${ready} ready`].filter((part): part is string => typeof part === "string");
  if (parts.length > 0) return { line: parts.join(" · "), busy: building + gating > 0 };
  return { line: status.idle ? "idle" : "nothing ready", busy: false };
}

function StatusLine({ shown, status, on, unread }: { shown: Shown | undefined; status: FactoryStatus | undefined; on: boolean | undefined; unread: string | undefined }) {
  if (on === undefined) return null;
  const problem = shown?.facts.problems.find((pr) => pr.todo.act && pr.line);
  const { line, busy } = unread ? { line: unread, busy: false } : statusWords(status);
  const [dot, words, tone] = problem ? ["bg-(--set-err)", problem.line ?? "", "text-(--set-err)"] : !on ? ["bg-(--set-dim)", "factory off", "text-(--set-muted)"] : [busy ? "bg-(--set-accent-text)" : "bg-(--set-dim)", line, "text-(--set-muted)"];
  return (
    <p className={`mt-1 flex min-w-0 items-baseline gap-2 pl-0.5 text-[13px] ${tone}`}>
      <span aria-hidden className={`size-1.5 shrink-0 -translate-y-px rounded-full ${dot}`} />
      <span className="truncate" title={words}>
        {words}
      </span>
    </p>
  );
}

const PRIORITY_LINE = "Priority: a free machine goes to the project furthest below its share. High takes about twice Normal's share, and Low about half.";

const childRow = "bg-neutral-950 text-xs text-neutral-300 @max-3xl:flex @max-3xl:flex-wrap @max-3xl:gap-x-3 @max-3xl:px-4 @max-3xl:py-2.5";
const childCell = "px-3 py-1.5 align-top @max-3xl:p-0 @max-3xl:empty:hidden";
const treeCell = "border-l border-neutral-700 py-1.5 pr-3 pl-4 align-top @max-3xl:w-full @max-3xl:border-l-0 @max-3xl:p-0 @max-3xl:pb-1";

const PRIORITIES: { value: Priority; label: string }[] = [
  { value: "high", label: "High" },
  { value: "normal", label: "Normal" },
  { value: "low", label: "Low" },
];

const MERGE_QUEUES: { value: MergeQueue; label: string }[] = [
  { value: "off", label: "Off" },
  { value: "press", label: "When I press" },
  { value: "auto", label: "Automatic" },
];

const joinIds = (ids: string[]) => [...ids].sort().join(" ");
const splitIds = (value: boolean | string | undefined) => (typeof value === "string" ? value.split(" ").filter((id) => id !== "") : []);

type AllowedChoice = { id: string; label: string };

function allowedChoices(machines: MachineView[], ids: string[], name: (id: string) => string): AllowedChoice[] {
  const listed = machines.filter((m) => m.listed);
  const left = [...new Set(ids)].filter((id) => !listed.some((m) => m.id === id));
  return [...listed.map((m) => ({ id: m.id, label: m.name })), ...left.map((id) => ({ id, label: `${name(id)} (no longer in the fleet)` }))];
}

function allowedLine(machines: MachineView[], value: boolean | string | undefined, name: (id: string) => string): string {
  const ids = splitIds(value);
  if (ids.length === 0) return "Any machine";
  return allowedChoices(machines, ids, name)
    .filter((choice) => ids.includes(choice.id))
    .map((choice) => choice.label)
    .join(", ");
}

function flat(id: string, f: ProjectFactory): Values {
  return {
    [keyOn(id)]: factoryReads(f),
    [keyLogins(id)]: showLogins(f.logins),
    [keyPriority(id)]: f.priority ?? "normal",
    [keyDirector(id)]: f.director ?? "",
    [keyMergeQueue(id)]: f.merge_queue ?? "off",
    [keyReleaseManager(id)]: f.release_manager ?? true,
    [keyMachines(id)]: joinIds(f.machines ?? []),
    [keyModel(id)]: f.model ?? "",
    [keyEffort(id)]: f.effort ?? "",
    ...Object.fromEntries(FOLLOWED.map((setting) => [keyFollows(id, setting), f.follows?.[setting] === true])),
  };
}

function flatHost(id: string, h: HostView): Values {
  return { [keyVims(id)]: overflowReads(h) || (h.on ? "paused" : false), [keyTemplate(id)]: h.template, [keyGate(id)]: h.gate_template };
}

function fieldsOf(projects: Project[], vimsIds: Set<string>, allowed: (value: boolean | string) => string): Field<Values>[] {
  const onOff = (v: boolean | string) => (v ? "on" : "off");
  const orFleet = (v: boolean | string) => (v === "" ? "all projects' default" : String(v));
  return [
    { key: FLEET_MODEL, label: "All projects model" },
    { key: FLEET_EFFORT, label: "All projects effort" },
    { key: FLEET_LOGIN, label: "Default GitHub login", show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
    { key: FLEET_ON, label: "All projects factory", show: (v: boolean | string) => (v ? "Enabled" : "Disabled") },
    { key: FLEET_PRIORITY, label: "All projects priority", show: (v: boolean | string) => PRIORITIES.find((o) => o.value === v)?.label ?? String(v) },
    ...projects.flatMap((p) => [
    ...FOLLOWED.map((setting) => ({ key: keyFollows(p.id, setting), label: `${p.name} ${inWords(setting)}`, show: (v: boolean | string) => (v ? FOLLOWING : "its own") })),
    { key: keyModel(p.id), label: `${p.name} model`, show: orFleet },
    { key: keyEffort(p.id), label: `${p.name} effort`, show: orFleet },
    { key: keyOn(p.id), label: `${p.name} factory`, show: (v: boolean | string) => (v ? "Enabled" : "Disabled") },
    { key: keyLogins(p.id), label: `${p.name} GitHub login`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
    { key: keyDirector(p.id), label: `${p.name} director`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
    { key: keyPriority(p.id), label: `${p.name} priority`, show: (v: boolean | string) => PRIORITIES.find((o) => o.value === v)?.label ?? String(v) },
    { key: keyMachines(p.id), label: `${p.name} allowed machines`, show: allowed },
    { key: keyMergeQueue(p.id), label: `${p.name} merge queue`, show: (v: boolean | string) => MERGE_QUEUES.find((o) => o.value === v)?.label ?? String(v) },
    { key: keyReleaseManager(p.id), label: `${p.name} Release Manager orders the queue`, show: onOff },
    ...(vimsIds.has(p.id)
      ? [
          { key: keyVims(p.id), label: `${p.name} overflow to vims`, show: (v: boolean | string) => (v === "paused" ? "paused" : onOff(v)) },
          { key: keyTemplate(p.id), label: `${p.name} vims template`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
          { key: keyGate(p.id), label: `${p.name} vims gate template`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
        ]
      : []),
  ]),
  ];
}

function Machines({ ids, machines }: { ids: string[]; machines: MachineView[] }) {
  return ids.map((id, i) => (
    <Fragment key={id}>
      {i > 0 && ", "}
      <Link to="/settings/machines/$machine" params={{ machine: id }} className="text-sky-300 hover:underline">
        {machines.find((m) => m.id === id)?.name ?? id}
      </Link>
    </Fragment>
  ));
}

const heldPlace = (machine: string, name: (id: string) => string) => integrationOf(machine)?.label ?? name(machine);

const withoutMachine = (message: string) => message.replace(/: [0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12} /i, ": ");

type Unended = { run: string; parts?: RunParts; step: string; place: ReactNode; pr?: string; number?: number };

const DRAIN_GUIDANCE = "A machine in the fleet runs an older Foundry, which cannot build one project on machines and Vims at once. Update every machine, then save again.";

function unendedRuns(runs: UnendedRun[], status: FactoryStatus | undefined, name: (id: string) => string): Unended[] {
  return runs.map((run): Unended => {
    const live = status?.runs.find((r) => r.run === run.run);
    const held = status?.held_up.find((h) => h.run === run.run);
    const pr = live?.pr_url ?? held?.pr_url ?? undefined;
    const place = live ? <RunPlace run={live} name={name} /> : held?.machine && <span>{heldPlace(held.machine, name)}</span>;
    return { run: run.run, parts: runParts(run), step: run.step, place, pr, number: prNumber(pr) };
  });
}

function UnendedRuns({ runs }: { runs: Unended[] }) {
  return (
    <>
      <ul aria-label="Runs that have not ended" className="mt-2 space-y-1.5 text-xs text-neutral-300">
        {runs.map((run) => (
          <li key={run.run} className="flex flex-wrap items-center gap-x-2 gap-y-1">
            {run.parts ? <Issue number={run.parts.issue} repo={run.parts} /> : <span>{run.run}</span>}
            <span className="text-sky-300">{run.step}</span>
            {run.place}
            {run.pr && run.number !== undefined && <PrLink url={run.pr} number={run.number} />}
          </li>
        ))}
      </ul>
      <p className="mt-2 text-xs text-neutral-400">{DRAIN_GUIDANCE}</p>
    </>
  );
}

function CoverageLine({ login, state, machines, readByActing = false }: { login: string; state: PageProps["state"]; machines: MachineView[]; readByActing?: boolean }) {
  const found = coverage(login, state.held, machines);
  if (!found) return null;
  const acting = readByActing ? machines.find((m) => m.acting === true) : undefined;
  const lacking = acting !== undefined && (found.missing.includes(acting.id) || found.unknown.includes(acting.id)) ? acting : undefined;
  if (lacking) {
    const others = (ids: string[]) => ids.filter((id) => id !== lacking.id);
    return <CoverageParts login={login} machines={machines} holding={found.holding} missing={others(found.missing)} unknown={others(found.unknown)} acting={lacking} />;
  }
  if (machines.length > 0 && found.holding.length === machines.length) {
    return (
      <p data-testid="coverage" title={login.trim()} className={`mt-1 text-xs ${found.none ? "text-amber-300" : "text-neutral-400"}`}>
        held on {machines.length}/{machines.length} machines
      </p>
    );
  }
  if (found.none) {
    return (
      <p data-testid="coverage" className="mt-1 text-xs text-amber-300">
        No online machine reports holding this login.
      </p>
    );
  }
  return <CoverageParts login={login} machines={machines} holding={found.holding} missing={found.missing} unknown={found.unknown} />;
}

function CoverageParts({ login, machines, holding, missing, unknown, acting }: { login: string; machines: MachineView[]; holding: string[]; missing: string[]; unknown: string[]; acting?: MachineView }) {
  const parts: [string, string[]][] = [
    ["held on", holding],
    ["not on", missing],
    ["unknown on", unknown],
  ];
  return (
    <p data-testid="coverage" className={`mt-1 text-xs ${acting ? "text-amber-300" : "text-neutral-400"}`}>
      {login.trim()}
      {parts
        .filter(([, ids]) => ids.length > 0)
        .map(([label, ids]) => (
          <Fragment key={label}>
            {" · "}
            {label} <Machines ids={ids} machines={machines} />
          </Fragment>
        ))}
      {acting && (
        <>
          {" · "}
          not on <Machines ids={[acting.id]} machines={machines} />, the acting coordinator
        </>
      )}
    </p>
  );
}

export const SettingsProjects: FC<PageProps> = ({ state, machines, here }) => {
  const projects = state.settings.projects;
  const context = useProjectFactory();
  const drafts = useComposerDrafts();
  const [adding, setAdding] = useState(false);
  const navigate = useNavigate();
  return (
    <Page
      title="Projects"
      intro="Set defaults for every project here, and override one where it needs something different. A project is a repo and a name, shared by every machine."
      action={
        <Modal
          open={adding}
          onOpenChange={setAdding}
          wide
          trigger={
            <button type="button" className={pageAction}>
              Add project
            </button>
          }
          title="Add project"
          description="A project is a repo and a name, shared by every machine."
        >
          <AddProjectForm
            onAdded={(projectId) => {
              setAdding(false);
              drafts.pickProject(projectId);
              void navigate({ to: ".", search: (s) => s, hash: projectSpot(projectId) });
            }}
            className="mt-4"
          >
            <button type="button" onClick={() => setAdding(false)} className={button}>
              Cancel
            </button>
          </AddProjectForm>
        </Modal>
      }
    >
      {projects.length === 0 && <p className="text-neutral-500">No projects yet.</p>}
      <Blocks projects={projects} context={context} state={state} machines={machines} here={here} />
    </Page>
  );
};

function Blocks({ projects, context, state, machines, here }: { projects: Project[]; context: Record<string, ProjectFactory> | undefined; state: PageProps["state"]; machines: MachineView[]; here: string | undefined }) {
  const acting = actingCoordinator(machines, here);
  const factoryAccess = settingAccess("factory", acting, state.protocols, state.protocol);
  const hostAccess = settingAccess("host", acting, state.protocols, state.protocol);
  const modelAccess = settingAccess("project_model", acting, state.protocols, state.protocol);
  const defaultsAccess = settingAccess("project_defaults", acting, state.protocols, state.protocol);
  const factoryReason = factoryAccess.editable ? undefined : factoryAccess.reason;
  const hostReason = hostAccess.editable ? undefined : hostAccess.reason;
  const client = useQueryClient();
  const id = useId();
  const [refused, setRefused] = useState<Record<string, ProjectRefusal>>({});
  const [fleetRefusal, setFleetRefusal] = useState<Refusal | undefined>();
  const [answered, setAnswered] = useState<Record<string, KeptAnswer>>({});
  const [answeredHost, setAnsweredHost] = useState<Record<string, { value: HostView; seq: number }>>({});
  const removal = useRemoval();
  const renaming = useRenaming();
  const [opened, setOpened] = useState<ReadonlySet<string>>(new Set());
  const navigate = useNavigate();
  const selected = readProject(useLocation({ select: (l) => l.hash }))?.mark;
  const setSelected = (projectId: string | undefined) => void navigate({ to: ".", search: (s) => s, hash: projectId === undefined ? "" : projectSpot(projectId) });
  const heading = useRef<HTMLHeadingElement>(null);
  const last = useRef(selected);
  const nameOf = machineName(machines, state.settings);
  const vimsIds = new Set(projects.filter((p) => onGithub(p.repo)).map((p) => p.id));
  const hostOf = (projectId: string): HostView | undefined => {
    if (!vimsIds.has(projectId)) return undefined;
    const kept = answeredHost[projectId];
    return kept && kept.seq === state.settings.seq ? kept.value : hostView(state.settings.project_host?.[projectId]);
  };

  if (context && Object.entries(answered).some(([pid, a]) => !stillKept(a, context[pid] ?? FACTORY_OFF))) {
    setAnswered((a) => Object.fromEntries(Object.entries(a).filter(([pid, kept]) => stillKept(kept, context[pid] ?? FACTORY_OFF))));
  }

  const savedOf = (projectId: string): ProjectFactory | undefined => {
    if (!context) return undefined;
    const held = context[projectId] ?? FACTORY_OFF;
    const kept = answered[projectId];
    return kept && stillKept(kept, held) ? kept.value : held;
  };

  const fields = fieldsOf(projects, vimsIds, (value) => allowedLine(machines, value, nameOf));
  const [fleetAnswer, setFleetAnswer] = useState<{ value: FactorySettings; seq: number } | undefined>();
  const fleet = fleetAnswer && fleetAnswer.seq === state.settings.seq ? fleetAnswer.value : (state.settings.factory ?? FACTORY_DEFAULTS);
  const known = context ? projects.map((p) => context[p.id] ?? FACTORY_OFF) : [];
  const now: Values = { [FLEET_MODEL]: fleet.model, [FLEET_EFFORT]: fleet.effort, [FLEET_LOGIN]: fleet.project_defaults?.login ?? commonLogin(known), [FLEET_ON]: fleet.project_defaults?.on ?? commonlyOn(known), [FLEET_PRIORITY]: fleet.project_defaults?.priority ?? "normal" };
  for (const p of projects) {
    const saved = savedOf(p.id);
    if (saved) Object.assign(now, flat(p.id, saved));
    const savedHost = hostOf(p.id);
    if (saved && savedHost) Object.assign(now, flatHost(p.id, savedHost));
  }
  const loginsKeys = new Set(projects.map((p) => keyLogins(p.id)));
  const vimsKeys = new Set(projects.map((p) => keyVims(p.id)));
  const trimmed = (v: Values): Values => Object.fromEntries(Object.entries(v).map(([k, x]) => [k, typeof x === "string" ? (loginsKeys.has(k) ? showLogins(parseLogins(x)) : x.trim()) : x]));
  const draft = useReviewDraft(
    now,
    (a, b) => diff(a, b, fields),
    (key, value) => value !== undefined && ((vimsKeys.has(key) && value === false && now[key] === "paused") || diff(trimmed(now), trimmed({ ...now, [key]: value }), fields).length === 0),
  );
  const { edits, moved, look, send } = draft;
  const values: Values = { ...draft.values };
  for (const p of projects) {
    const saved = savedOf(p.id);
    if (!saved || keyVims(p.id) in edits) continue;
    if (pausedHostBlocks(hostOf(p.id), saved, { on: values[keyOn(p.id)] === true || saved.on, logins: parseLogins(String(values[keyLogins(p.id)])) }, state.settings.host?.vims?.login)) values[keyVims(p.id)] = false;
  }
  const changes = diff(trimmed(now), trimmed(values), fields);
  const stale = changes.map((c) => c.key).filter((key) => moved.has(key));
  useLeaveGuard(changes.length > 0);

  const set = (projectId: string, key: string, value: boolean | string) => {
    if (!factoryAccess.editable && (factoryKeys(projectId).includes(key) || fleetKeys.includes(key))) return;
    if (!hostAccess.editable && hostKeys(projectId).includes(key)) return;
    if (!modelAccess.editable && (key === keyModel(projectId) || key === keyEffort(projectId))) return;
    setRefused((r) => Object.fromEntries(Object.entries(r).filter(([id]) => id !== projectId)));
    draft.set({ [key]: value });
  };

  const discard = () => {
    draft.discard();
    setOpened(new Set());
    setRefused({});
    setFleetRefusal(undefined);
  };

  const saveFleet = async (): Promise<{ landed: Values; refusal?: Refusal }> => {
    if (!changes.some((c) => fleetKeys.includes(c.key))) return { landed: {} };
    if (!factoryAccess.editable) return { landed: {}, refusal: { key: FLEET_MODEL, message: factoryAccess.reason } };
    if (!defaultsAccess.editable && changes.some((c) => [FLEET_LOGIN, FLEET_ON, FLEET_PRIORITY].includes(c.key))) return { landed: {}, refusal: { key: FLEET_ON, message: defaultsAccess.reason } };
    try {
      const answer = await saveFactorySettings(
        {
          paused: fleet.paused,
          pool: fleet.pool ?? "ignore",
          model: String(values[FLEET_MODEL]).trim(),
          effort: String(values[FLEET_EFFORT]).trim(),
          max_runs: fleet.max_runs,
          max_gates: fleet.max_gates,
          poll_seconds: fleet.poll_seconds,
          feedback_seconds: fleet.feedback_seconds,
          ...codexSent(CODEX_OPEN.builds, codexTexts(fleet.codex), false),
          ...(changes.some((c) => [FLEET_LOGIN, FLEET_ON, FLEET_PRIORITY].includes(c.key)) ? { project_defaults: { login: String(values[FLEET_LOGIN]).trim(), on: values[FLEET_ON] === true, priority: String(values[FLEET_PRIORITY]) as Priority } } : {}),
        },
        fleet.codex,
        fleet.project_defaults,
      );
      setFleetAnswer({ value: answer, seq: state.settings.seq });
      const kept = answer.project_defaults;
      return { landed: { [FLEET_MODEL]: answer.model, [FLEET_EFFORT]: answer.effort, ...(kept ? { [FLEET_LOGIN]: kept.login, [FLEET_ON]: kept.on, [FLEET_PRIORITY]: kept.priority } : {}) } };
    } catch (e) {
      const named = refusedField(e, ["model", "effort", "project_defaults"]);
      return { landed: {}, refusal: { key: named === "effort" ? FLEET_EFFORT : named === "project_defaults" ? FLEET_ON : FLEET_MODEL, message: e instanceof Error ? e.message : "The defaults were not saved." } };
    }
  };

  const save = async (): Promise<Refusal[]> => {
    const changed = projects.filter((p) => changes.some((c) => c.key.startsWith(`${p.id}:`)));
    const sent = { ...edits };
    const land = send([...fleetKeys, ...changed.flatMap((p) => [...factoryKeys(p.id), ...hostKeys(p.id)])].filter((key) => key in sent));
    const fleetSaved = await saveFleet();
    type Outcome = { factory?: ProjectFactory; host?: HostView; refusal?: ProjectRefusal };
    const defaultChanged = (setting: Followed) => fleetSaved.refusal === undefined && changes.some((c) => c.key === fleetKeyOf[setting]);
    const startsToFollow = (p: Project, setting: Followed) =>
      defaultChanged(setting) && equalsDefault(p.id, setting, values) && !(setting === "login" && defaults.login !== "" && sameLogins([String(values[keyDirector(p.id)])], [defaults.login]));
    const followsNext = (p: Project, setting: Followed): boolean => {
      const key = keyFollows(p.id, setting);
      if (changes.some((c) => c.key === key)) return values[key] === true;
      return now[key] === true ? !changes.some((c) => c.key === settingKey[setting](p.id)) : startsToFollow(p, setting);
    };
    const saveOne = async (p: Project): Promise<Outcome> => {
      const touched = (keys: string[]) => changes.some((c) => keys.includes(c.key));
      const factoryChanged = touched(factoryKeys(p.id));
      const storedFactory = savedOf(p.id) ?? FACTORY_OFF;
      const storedHost = hostOf(p.id) ?? hostView(undefined);
      const vimsEdited = touched([keyVims(p.id)]);
      const hostChanged = touched(hostKeys(p.id));
      const outcome: Outcome = {};
      const lockedKey = (keys: string[]) => keys.find((key) => key in sent) ?? keys[0];
      if (factoryChanged && !factoryAccess.editable) return { refusal: { key: lockedKey(factoryKeys(p.id)), message: factoryAccess.reason } };
      if (hostChanged && !hostAccess.editable) return { refusal: { key: lockedKey(hostKeys(p.id)), message: hostAccess.reason } };
      if (touched([keyModel(p.id), keyEffort(p.id)]) && !modelAccess.editable) return { refusal: { key: lockedKey([keyModel(p.id), keyEffort(p.id)]), message: modelAccess.reason } };
      if (touched(followKeys(p.id)) && !defaultsAccess.editable) return { refusal: { key: keyOn(p.id), message: defaultsAccess.reason } };
      const sendFactory = async (): Promise<boolean> => {
        try {
          outcome.factory = await saveProjectFactory(
            p.id,
            {
              ...(touched([keyOn(p.id)]) ? factorySwitch(storedFactory, values[keyOn(p.id)] === true) : { on: storedFactory.on, paused: storedFactory.paused }),
              logins: parseLogins(String(values[keyLogins(p.id)])),
              ...(changes.some((c) => c.key === keyDirector(p.id)) ? { director: String(values[keyDirector(p.id)]).trim() } : {}),
              ...(touched([keyMergeQueue(p.id)]) ? { merge_queue: String(values[keyMergeQueue(p.id)]) as MergeQueue } : {}),
              ...(touched([keyReleaseManager(p.id)]) ? { release_manager: values[keyReleaseManager(p.id)] === true } : {}),
              ...(changes.some((c) => c.key === keyMachines(p.id)) ? { machines: splitIds(values[keyMachines(p.id)]) } : {}),
              ...(changes.some((c) => c.key === keyModel(p.id)) ? { model: String(values[keyModel(p.id)]) } : {}),
              ...(changes.some((c) => c.key === keyEffort(p.id)) ? { effort: String(values[keyEffort(p.id)]) } : {}),
              ...(seeded ? { follows: { login: followsNext(p, "login"), on: followsNext(p, "on"), priority: followsNext(p, "priority") } } : {}),
            },
            touched([keyPriority(p.id), keyFollows(p.id, "priority")]) ? (String(values[keyPriority(p.id)]) as Priority) : undefined,
            { priority: String(now[keyPriority(p.id)]) as Priority, director: String(now[keyDirector(p.id)]), merge_queue: String(now[keyMergeQueue(p.id)]) as MergeQueue, machines: splitIds(now[keyMachines(p.id)]), model: String(now[keyModel(p.id)]), effort: String(now[keyEffort(p.id)]) },
          );
          return true;
        } catch (e) {
          const field = factoryRefusalField(e instanceof ApiError ? e.field : undefined);
          const edited = factoryKeys(p.id).filter((key) => key in sent);
          const key = field ? { logins: keyLogins, on: keyOn, paused: keyOn, priority: keyPriority, director: keyDirector, merge_queue: keyMergeQueue, release_manager: keyReleaseManager, machines: keyMachines, model: keyModel, effort: keyEffort, follows: keyOn }[field](p.id) : edited.includes(keyLogins(p.id)) ? keyLogins(p.id) : (edited[0] ?? keyOn(p.id));
          outcome.refusal = { key, message: e instanceof Error ? e.message : "The factory setting was not saved." };
          return false;
        }
      };
      const sendHost = async (): Promise<boolean> => {
        try {
          const answer = hostView(
            await saveProjectHost(p.id, { ...(vimsEdited ? overflowSwitch(values[keyVims(p.id)] === true) : { on: storedHost.on, paused: storedHost.paused }), template: String(values[keyTemplate(p.id)]), gate_template: String(values[keyGate(p.id)]) }),
          );
          outcome.host = { ...answer, login: answer.login || (hostOf(p.id)?.login ?? "") };
          return true;
        } catch (e) {
          const message = e instanceof Error ? withoutMachine(e.message) : "The Vims setting was not saved.";
          const field = hostRefusalField(e instanceof ApiError ? e.field : undefined);
          outcome.refusal = field === "login" ? { vimsLogin: true, message } : { key: field && hostRefusalKey[field](p.id), message, runs: e instanceof ApiError ? e.runs : undefined };
          return false;
        }
      };
      const steps = [factoryChanged && sendFactory, hostChanged && sendHost].filter((step): step is () => Promise<boolean> => step !== false);
      if (vimsEdited && values[keyVims(p.id)] === false) steps.reverse();
      for (const step of steps) if (!(await step())) break;
      return outcome;
    };
    const results = await Promise.all(changed.map(saveOne));
    const refusals: Refusal[] = fleetSaved.refusal ? [fleetSaved.refusal] : [];
    setFleetRefusal(fleetSaved.refusal);
    const nextRefused: Record<string, ProjectRefusal> = {};
    const kept: Record<string, ProjectFactory> = {};
    const keptHost: Record<string, HostView> = {};
    const landed: Values = { ...fleetSaved.landed };
    results.forEach((result, i) => {
      const p = changed[i];
      if (result.refusal) {
        nextRefused[p.id] = result.refusal;
        refusals.push(result.refusal);
      }
      if (result.factory) {
        kept[p.id] = result.factory;
        Object.assign(landed, flat(p.id, result.factory));
      }
      if (result.host) {
        keptHost[p.id] = result.host;
        Object.assign(landed, flatHost(p.id, result.host));
      }
    });
    setAnsweredHost((a) => ({ ...a, ...Object.fromEntries(Object.entries(keptHost).map(([pid, value]) => [pid, { value, seq: state.settings.seq }])) }));
    const prior = answered;
    setAnswered((a) => ({ ...a, ...Object.fromEntries(Object.entries(kept).map(([pid, value]) => [pid, keepAnswer(prior[pid], value, context?.[pid] ?? FACTORY_OFF)])) }));
    setRefused((r) => ({ ...r, ...nextRefused }));
    setOpened(new Set());
    land(landed);
    if (Object.keys(kept).length > 0 || Object.keys(fleetSaved.landed).length > 0) void client.invalidateQueries({ queryKey: factoryKey });
    return refusals;
  };

  const { data: overview, isError: unreadable } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, retry: false });
  const unread = overview ? undefined : unreadable ? "status could not be read" : "reading status…";
  const reading = readFactory(overview, state.factory, state.settings, nameOf);
  const defaults: Defaults = { login: String(values[FLEET_LOGIN]), on: values[FLEET_ON] === true, priority: String(values[FLEET_PRIORITY]) as Priority, model: String(values[FLEET_MODEL]), effort: String(values[FLEET_EFFORT]) };
  const valueOf = (pid: string, setting: Setting, from: Values = values) => String(from[settingKey[setting](pid)]);
  const seeded = fleet.project_defaults !== undefined;
  const reasonOf = (access: Access) => (access.editable ? undefined : access.reason);
  const lockOf = (setting: Setting, forAll: boolean): string | undefined =>
    reasonOf(factoryAccess) ?? (followed(setting) ? (forAll || seeded ? reasonOf(defaultsAccess) : undefined) : forAll ? undefined : reasonOf(modelAccess));
  const equalsDefault = (pid: string, setting: Followed, from: Values) => {
    const value = valueOf(pid, setting, from);
    return (setting === "login" && value === "") || value === String(from === now ? now[fleetKeyOf[setting]] : values[fleetKeyOf[setting]]);
  };
  const followsIn = (pid: string, setting: Setting, from: Values) => {
    if (!followed(setting)) return valueOf(pid, setting, from) === "";
    return seeded ? from[keyFollows(pid, setting)] === true : equalsDefault(pid, setting, from);
  };
  const inherits = (pid: string, setting: Setting) => followsIn(pid, setting, values) && !opened.has(settingKey[setting](pid));
  const followers = (setting: Setting) => projects.filter((p) => savedOf(p.id) && (followsIn(p.id, setting, now) || (followed(setting) && equalsDefault(p.id, setting, values)))).length;
  const overridesOf = (pid: string, from: Values = now) => SETTINGS.filter((s) => !followsIn(pid, s, from));
  const overridden = projects.filter((p) => savedOf(p.id) && overridesOf(p.id).length > 0).length;
  const markOf = (key: string) => changeMark({ changed: changes.some((c) => c.key === key), stale: stale.includes(key) });
  const selectedProject = projects.find((p) => projectSpot(p.id) === selected);
  useEffect(() => {
    const was = last.current;
    if (was === selected) return;
    last.current = selected;
    if (document.activeElement && document.activeElement !== document.body) return;
    if (selectedProject) heading.current?.focus();
    else document.querySelector<HTMLElement>(`[data-opens="${CSS.escape(was ?? "")}"]`)?.focus();
  }, [selected, selectedProject]);

  const setDefault = (setting: Setting, next: string) => {
    if (lockOf(setting, true)) return;
    setFleetRefusal(undefined);
    draft.set({ [fleetKeyOf[setting]]: setting === "on" ? next === "true" : next });
  };

  const shownOf = (pid: string, setting: Setting) => {
    const v = valueOf(pid, setting);
    if (followsIn(pid, setting, values)) return "";
    return settingText(setting, v);
  };

  const readingOf = (p: Project) => reading.shown.find((r) => r.entry.id === p.id);

  const projectLine = (p: Project, chosen: boolean, onPick: () => void, compact: boolean) => {
    const saved = savedOf(p.id);
    const own = saved ? COLUMNS.filter((setting) => shownOf(p.id, setting) !== "") : [];
    return (
      <div key={p.id} className="contents">
        <button
          type="button"
          aria-current={chosen || undefined}
          aria-label={`Edit ${p.name}`}
          data-opens={projectSpot(p.id)}
          onClick={onPick}
          className={`group flex w-full items-center gap-3 border-l-2 px-5 py-3.5 text-left ${chosen ? "border-l-(--set-accent-text) bg-(--set-accent-wash)" : "border-l-transparent hover:bg-(--set-raised)/50"}`}
        >
          <span className="min-w-0 flex-1">
            <span className="flex min-w-0 items-center gap-2.5">
              <ProjectTag name={p.name} />
              <span className="truncate font-semibold text-(--set-text)" title={p.repo}>
                {p.name}
              </span>
            </span>
            <StatusLine shown={readingOf(p)} status={state.factory?.[p.id]} on={saved ? now[keyOn(p.id)] === true : undefined} unread={unread} />
            {!compact && own.length > 0 && (
              <span className="mt-2.5 flex flex-wrap gap-2 @4xl:hidden">
                {own.map((setting) => (
                  <Mark key={setting} shown={`${SETTING_LABEL[setting]}: ${shownOf(p.id, setting)}`} />
                ))}
              </span>
            )}
          </span>
          {!compact && saved && (
            <>
              {COLUMNS.map((setting) => (
                <span key={setting} className={`${rail} -my-3.5 hidden w-36 shrink-0 place-items-center self-stretch py-3.5 @4xl:grid`}>
                  <Mark shown={shownOf(p.id, setting)} />
                </span>
              ))}
            </>
          )}
          <span className={`flex w-4 shrink-0 items-center justify-end gap-1.5 @4xl:w-16 text-[13px] font-medium ${chosen ? "text-(--set-accent-text)" : "text-(--set-muted) group-hover:text-(--set-accent-text)"}`}>
            {!compact && <span className="hidden @4xl:group-hover:inline">Edit</span>}
            <ChevronIcon className={chosen ? "rotate-[-90deg]" : "-rotate-90"} />
          </span>
        </button>
      </div>
    );
  };

  const changedNote = (key: string) => {
    if (!stale.includes(key)) return undefined;
    const field = fields.find((f) => f.key === key);
    return <p className="mt-1 text-xs text-amber-300">{`This changed elsewhere, to ${field?.show?.(now[key]) ?? String(now[key])}, since you edited it.`}</p>;
  };

  const defaultControl = (setting: Setting, label: string) => {
    const key = fleetKeyOf[setting];
    const mark = markOf(key);
    return (
      <>
        <span {...mark.attributes} className={`relative block ${mark.className}`}>
          {defaultPicker(setting, label)}
        </span>
        {changedNote(key)}
      </>
    );
  };

  const defaultPicker = (setting: Setting, label: string) => {
    const locked = !!lockOf(setting, true);
    if (setting === "model")
      return (
        <ModelPicker
          model={defaults.model}
          onModel={(model) => setDefault("model", model)}
          disabled={locked}
          trigger={() => (
            <button type="button" aria-label={label} title={defaults.model} disabled={locked} className={defaultPick}>
              <span className="min-w-0 flex-1 truncate text-left">{defaults.model}</span>
              <ChevronIcon className="-mr-6 shrink-0 text-(--set-muted)" />
            </button>
          )}
        />
      );
    if (setting === "effort") return <EffortPicker aria-label={label} value={defaults.effort} disabled={locked} onChange={(next) => setDefault("effort", next)} className={defaultBox} />;
    const options = setting === "on" ? ON_OPTIONS : setting === "priority" ? PRIORITIES : loginOptions(defaults.login);
    return (
      <>
        <select aria-label={label} value={String(defaults[setting])} disabled={locked} onChange={(e) => setDefault(setting, e.target.value)} className={`${defaultPick} appearance-none`}>
          {options.map((o) => (
            <option key={o.value} value={o.value}>
              {o.label}
            </option>
          ))}
        </select>
        <ChevronIcon className="pointer-events-none absolute top-1/2 right-3 -translate-y-1/2 text-(--set-muted)" />
      </>
    );
  };

  const storedLogins = heldLogins(state.held, machines);
  const loginOptions = (current: string) => loginChoices(storedLogins, current);
  const loginHint = (current: string) =>
    !storedLogins.some((login) => login !== current) && (
      <p className="mt-1.5 text-xs text-(--set-dim)">
        To offer another login here, run <code className="rounded bg-(--set-raised) px-1 py-px font-mono text-(--set-text) select-all">foundryd secret set github:&lt;login&gt;</code> on the coordinator.
      </p>
    );

  const noteOf = (pid: string, key: string) => {
    const note = refused[pid];
    const refusal = note?.key === key ? note.message : undefined;
    return refusal ? <p className="mt-1 text-xs text-red-400">{refusal}</p> : changedNote(key);
  };

  const overrideControl = (p: Project, setting: Setting) => {
    const key = settingKey[setting](p.id);
    const v = valueOf(p.id, setting);
    const label = `${SETTING_LABEL[setting]} for ${p.name}`;
    if (setting === "model")
      return (
        <ModelPicker
          model={v || defaults.model}
          onModel={(next) => set(p.id, key, next)}
          disabled={!!lockOf(setting, false)}
          trigger={() => (
            <button type="button" aria-label={label} title={v || defaults.model} disabled={!!lockOf(setting, false)} className={`${overridePick} flex items-center`}>
              <span className="min-w-0 flex-1 truncate text-left">{v || defaults.model}</span>
              <ChevronIcon className="-mr-6 shrink-0" />
            </button>
          )}
        />
      );
    if (setting === "effort") return <EffortPicker aria-label={label} value={v} disabled={!!lockOf(setting, false)} onChange={(next) => set(p.id, key, next)} className={overrideBox} />;
    const options = setting === "on" ? ON_OPTIONS : setting === "priority" ? PRIORITIES : loginOptions(v);
    return (
      <span className="relative block">
        <select aria-label={label} value={setting === "on" ? String(values[key] === true) : v} disabled={!!lockOf(setting, false)} onChange={(e) => set(p.id, key, setting === "on" ? e.target.value === "true" : e.target.value)} className={`${overridePick} appearance-none`}>
          {options.map((o) => (
            <option key={o.value} value={o.value}>
              {o.label}
            </option>
          ))}
        </select>
        <ChevronIcon className="pointer-events-none absolute top-1/2 right-3 -translate-y-1/2 text-(--set-accent-text)" />
      </span>
    );
  };

  const fromDefault = (pid: string, setting: Setting): Values => {
    if (!followed(setting)) return { [settingKey[setting](pid)]: "" };
    const value = setting === "on" ? defaults.on : setting === "login" ? defaults.login : defaults.priority;
    return { ...(seeded ? { [keyFollows(pid, setting)]: true } : {}), [settingKey[setting](pid)]: value };
  };

  const override = (p: Project, setting: Setting) => {
    if (lockOf(setting, false)) return;
    if (!followed(setting)) return draft.set({ [settingKey[setting](p.id)]: defaults[setting] });
    if (seeded) return draft.set({ [keyFollows(p.id, setting)]: false });
    setOpened((keys) => new Set(keys).add(settingKey[setting](p.id)));
  };

  const close = (pid: string, settings: readonly Setting[]) => setOpened((keys) => new Set([...keys].filter((key) => !settings.some((setting) => settingKey[setting](pid) === key))));

  const resetLock = (p: Project) => SETTINGS.filter((s) => !followsIn(p.id, s, values)).some((s) => lockOf(s, false));

  const toDefault = (p: Project, setting: Setting) => {
    if (lockOf(setting, false)) return;
    close(p.id, [setting]);
    draft.set(fromDefault(p.id, setting));
  };

  const resetAll = (p: Project) => {
    if (resetLock(p)) return;
    close(p.id, SETTINGS);
    draft.set(Object.assign({}, ...SETTINGS.filter((s) => !followsIn(p.id, s, values)).map((s) => fromDefault(p.id, s))));
  };

  const menu = (p: Project) => (
    <Popover.Root
      modal={false}
      onOpenChange={(opened) => {
        if (!opened) return;
        removal.setConfirming(null);
        renaming.setRenaming(null);
      }}
    >
      <Popover.Trigger aria-label={`More for ${p.name}`} className="grid size-9 place-items-center rounded-lg text-(--set-muted) hover:bg-(--set-raised) hover:text-(--set-text)">
        …
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content aria-label={`More for ${p.name}`} side="left" align="start" sideOffset={4} collisionPadding={8} className="z-50 flex flex-col items-end gap-1.5 rounded-md border border-neutral-700 bg-neutral-900 p-1.5 whitespace-nowrap shadow-lg">
          {renaming.renaming === p.id ? (
            <RenameForm project={p} renaming={renaming} />
          ) : (
            <>
              <button
                type="button"
                onClick={() => {
                  renaming.rename.reset();
                  removal.setConfirming(null);
                  renaming.setRenaming(p.id);
                }}
                disabled={renaming.rename.isPending}
                aria-label={`Rename ${p.name}`}
                className={button}
              >
                Rename
              </button>
              <div className="flex gap-1.5">
                <RemoveButtons project={p} removal={removal} />
              </div>
            </>
          )}
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );

  const detail = (p: Project) => {
    const saved = savedOf(p.id);
    const savedHost = hostOf(p.id);
    const note = refused[p.id];
    const status = state.factory?.[p.id];
    const unended = note?.runs ? unendedRuns(note.runs, status, nameOf) : [];
    const listRuns = unended.length > 0;
    const isChanged = (key: string) => changes.some((c) => c.key === key);
    const isStale = (key: string) => stale.includes(key);
    const noteFor = (key: string) => noteOf(p.id, key);
    const overflow = values[keyVims(p.id)] === true;
    const finishing = overflow ? 0 : (status?.runs?.filter((r) => r.host?.kind === "vims").length ?? 0);
    const idle = status?.idle;
    const own = saved ? SETTINGS.filter((s) => !inherits(p.id, s)).length : 0;
    const problems = readingOf(p)?.facts.problems.filter((problem) => problem.line && problem.todo.act) ?? [];
    return (
      <section aria-label={p.name} id={`project-${p.id}`} className="@container min-w-0">
        <header className="flex flex-wrap items-center gap-x-4 gap-y-3 border-b border-(--set-border) bg-(--set-accent-wash) px-6 py-5 @max-xl:px-4">
          <div className="min-w-0 flex-1 basis-60">
            <h3 ref={heading} tabIndex={-1} className="flex items-center gap-3 text-[22px] font-semibold text-(--set-text)">
              <ProjectTag name={p.name} />
              <span className="min-w-0 break-words">{p.name}</span>
            </h3>
            {saved && <p className="mt-1.5 text-[13px] text-(--set-muted)">{`${own} ${own === 1 ? "override" : "overrides"} · ${SETTINGS.length - own} inherited ${SETTINGS.length - own === 1 ? "setting" : "settings"}`}</p>}
          </div>
          <button type="button" disabled={own === 0 || !!resetLock(p)} onClick={() => resetAll(p)} className="flex h-10 items-center gap-2.5 rounded-lg border border-(--set-border) bg-(--set-card) px-4 text-sm text-(--set-text) hover:bg-(--set-raised) disabled:opacity-50">
            Reset all to defaults
            <ResetIcon />
          </button>
          {menu(p)}
        </header>
        <div className="px-6 @max-xl:px-4">
          {problems.length > 0 && (
            <div className="space-y-2 py-4">
              {problems.map((problem) => (
                <div key={problem.key}>
                  <p className="text-[13px] text-(--set-err)">{problem.line}</p>
                  <TodoLine todo={problem.todo} name={nameOf} known={(machineId) => machines.some((m) => m.id === machineId && m.listed)} />
                </div>
              ))}
            </div>
          )}
          {saved && [...new Set(SETTINGS.map((setting) => lockOf(setting, false)))].map((reason) => <LockedReason key={reason ?? ""} reason={reason} className="mt-3" />)}
          <RemoveRefusal project={p} removal={removal} />
          <RenameRefusal project={p} renaming={renaming} />
          {note && note.key === undefined && !note.vimsLogin && (
            <p role="alert" className="mt-2 text-xs text-red-400">
              {note.message}
            </p>
          )}
        </div>
        {saved ? (
          <table className="w-full table-fixed border-collapse text-left text-sm @max-xl:mt-3 @max-xl:block">
            <colgroup>
              <col className="w-[30%]" />
              <col className="w-[22%]" />
              <col />
              <col className="w-44" />
            </colgroup>
            <thead className="text-[13px] text-(--set-muted) @max-xl:hidden">
              <tr className="border-b border-(--set-border)">
                <th scope="col" className="px-6 py-3 font-medium">
                  Setting
                </th>
                <th scope="col" className="px-2 py-3 font-medium">
                  All projects
                </th>
                <th scope="col" title={p.name} className="truncate px-2 py-3 font-semibold text-(--set-text)">
                  {p.name}
                </th>
                <td />
              </tr>
            </thead>
            <tbody className="@max-xl:block">
              {SETTINGS.map((setting) => {
                const key = settingKey[setting](p.id);
                const inherited = inherits(p.id, setting);
                const mark = changeMark({ changed: isChanged(key), stale: isStale(key) });
                return (
                  <tr key={setting} {...mark.attributes} className={`border-b border-(--set-border) last:border-b-0 @max-xl:grid @max-xl:grid-cols-[minmax(0,1fr)_auto] @max-xl:items-center @max-xl:gap-x-3 @max-xl:gap-y-2.5 @max-xl:px-4 @max-xl:py-4 ${inherited ? "" : "bg-(--set-accent-wash)"} ${mark.className}`}>
                    <td className="px-6 py-4 align-middle @max-xl:col-span-2 @max-xl:p-0">
                      <p className="text-[15px] font-semibold text-(--set-text)">{SETTING_LABEL[setting]}</p>
                      <p className="mt-1 text-[13px] text-(--set-muted)">{SETTING_HELP[setting]}</p>
                      {setting === "login" && saved.on && saved.logins.map((login) => <CoverageLine key={login} login={login} state={state} machines={machines} />)}
                      {setting === "login" && !inherited && loginHint(valueOf(p.id, setting))}
                      {noteFor(key)}
                    </td>
                    <td className="px-2 py-4 align-middle @max-xl:p-0">
                      <span className="flex items-center gap-3">
                        <span className="hidden text-[13px] whitespace-nowrap text-(--set-muted) @max-xl:inline">Default</span>
                        <span title={settingText(setting, followValue(setting, defaults), defaults)} className={`min-w-0 truncate text-[15px] ${inherited ? "text-(--set-text)" : "text-(--set-muted)"}`}>{settingText(setting, followValue(setting, defaults), defaults)}</span>
                        <span aria-hidden className="flex flex-1 items-center gap-1 text-(--set-dim) @max-xl:hidden">
                          {inherited ? <Mark shown="" /> : branchIcon}
                          <span className={`h-px flex-1 ${inherited ? "bg-(--set-border)" : "bg-(--set-accent-text)"}`} />›
                        </span>
                      </span>
                    </td>
                    <td className={`px-2 py-4 align-middle @max-xl:order-last @max-xl:col-span-2 @max-xl:p-0 ${inherited ? "@max-xl:hidden" : ""}`}>{inherited ? <span className="text-[15px] text-(--set-muted)">Inherited</span> : overrideControl(p, setting)}</td>
                    <td className="py-4 pr-6 pl-2 text-right align-middle @max-xl:p-0">
                      {inherited ? (
                        <button type="button" disabled={!!lockOf(setting, false)} aria-label={`Override ${SETTING_LABEL[setting]}`} onClick={() => override(p, setting)} className={sideButton}>
                          Override
                          {branchIcon}
                        </button>
                      ) : (
                        <button type="button" disabled={!!lockOf(setting, false)} aria-label={`Use default for ${SETTING_LABEL[setting]}`} onClick={() => toDefault(p, setting)} className={sideButton}>
                          Use default
                          <ResetIcon />
                        </button>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        ) : (
          <p className="px-6 py-4 text-xs text-(--set-dim)">The factory setting shows once the daemon&apos;s settings arrive.</p>
        )}
        <p className="flex items-center gap-2.5 border-t border-(--set-border) px-6 py-4 text-[13px] text-(--set-muted)">
          <InfoIcon className="text-(--set-dim)" />
          {`Overrides apply only to ${p.name}. Choose Use default to follow future changes to All projects.`}
        </p>
        <table className="w-full table-fixed border-collapse border-t border-(--set-border) text-left text-sm">
          <colgroup className="@max-3xl:hidden">
            <col className="w-6" />
            <col />
            <col className="w-28" />
            <col className="w-24" />
            <col className="w-20" />
            <col className="w-36" />
            <col className="w-28" />
          </colgroup>
          <tbody className="@max-3xl:block [&>tr]:@max-3xl:w-full [&>tr:not([data-child])]:@max-3xl:block [&>tr:not([data-child])>td]:@max-3xl:block">
            <ChildRows status={status} machines={machines} name={nameOf} />
            {saved && (
              <tr>
                <td colSpan={7} className="px-5 pb-3">
                  <Row label="Director login" help={HELP.director} htmlFor={`${id}-${p.id}-director`} changed={isChanged(keyDirector(p.id))} stale={isStale(keyDirector(p.id))} note={noteFor(keyDirector(p.id))}>
                    <input
                      id={`${id}-${p.id}-director`}
                      aria-label={`Director login for ${p.name}`}
                      autoComplete="off"
                      spellCheck={false}
                      value={String(values[keyDirector(p.id)])}
                      disabled={!factoryAccess.editable}
                      onChange={(e) => set(p.id, keyDirector(p.id), e.target.value)}
                      className={`${field} font-mono`}
                    />
                    {saved.on && <CoverageLine login={saved.director ?? ""} state={state} machines={machines} readByActing />}
                  </Row>
                </td>
              </tr>
            )}
                    {saved && (
                      <tr>
                        <td colSpan={7} className="px-3 pb-3">
                          <Row
                            label="Allowed machines"
                            help={HELP.machines}
                            changed={isChanged(keyMachines(p.id))}
                            stale={isStale(keyMachines(p.id))}
                            note={
                              <>
                                {noteFor(keyMachines(p.id))}
                                <LockedReason reason={factoryReason} />
                              </>
                            }
                          >
                            <AllowedMachines
                              label={`Allowed machines for ${p.name}`}
                              choices={allowedChoices(machines, [...splitIds(now[keyMachines(p.id)]), ...splitIds(values[keyMachines(p.id)])], nameOf)}
                              chosen={splitIds(values[keyMachines(p.id)])}
                              line={allowedLine(machines, values[keyMachines(p.id)], nameOf)}
                              disabled={!factoryAccess.editable}
                              onChange={(ids) => set(p.id, keyMachines(p.id), joinIds(ids))}
                            />
                          </Row>
                        </td>
                      </tr>
                    )}
                    {saved && savedHost && (
                      <tr>
                        <td colSpan={7} className="px-3 pb-3">
                          <div data-testid="vims-block" className="mt-1 border-t border-neutral-800 pt-3">
                            <h4 className="text-xs font-semibold tracking-wide text-neutral-400 uppercase">Vims</h4>
                            {idle && <p className="mt-2 text-xs text-amber-300">{`Idle: ${localTimes(idle)}`}</p>}
                            <Row
                              label="Overflow to Vims"
                              help="When no machine has room, build this project's issues on Vims. It needs a Vims template. A run stays on the host it started on."
                              htmlFor={`${id}-${p.id}-vims`}
                              changed={isChanged(keyVims(p.id))}
                              stale={isStale(keyVims(p.id))}
                              note={
                                <>
                                  {finishing > 0 && <p className="mt-1 text-xs text-neutral-400">{finishing === 1 ? "1 run still finishing on Vims" : `${finishing} runs still finishing on Vims`}</p>}
                                  {noteFor(keyVims(p.id))}
                                  {listRuns && <UnendedRuns runs={unended} />}
                                  <LockedReason reason={hostReason} />
                                </>
                              }
                            >
                              <Switch id={`${id}-${p.id}-vims`} label={`Overflow to Vims for ${p.name}`} checked={overflow} disabled={!hostAccess.editable} onChange={(next) => set(p.id, keyVims(p.id), next)} />
                            </Row>
                                <Row label="Vims template" help="The Vims template a run's workspace is made from. Overflow to Vims needs one." htmlFor={`${id}-${p.id}-template`} changed={isChanged(keyTemplate(p.id))} stale={isStale(keyTemplate(p.id))} note={
                                    <>
                                      {noteFor(keyTemplate(p.id))}
                                      <LockedReason reason={hostReason} />
                                    </>
                                  }
                                >
                                  <input
                                    id={`${id}-${p.id}-template`}
                                    aria-label={`Vims template for ${p.name}`}
                                    autoComplete="off"
                                    spellCheck={false}
                                    value={String(values[keyTemplate(p.id)])}
                                    disabled={!hostAccess.editable}
                                    onChange={(e) => set(p.id, keyTemplate(p.id), e.target.value)}
                                    className={`${field} font-mono`}
                                  />
                                </Row>
                                <Row label="Vims gate template" help="The Vims template the gate runs in." htmlFor={`${id}-${p.id}-gate`} changed={isChanged(keyGate(p.id))} stale={isStale(keyGate(p.id))} note={
                                    <>
                                      {noteFor(keyGate(p.id))}
                                      <LockedReason reason={hostReason} />
                                    </>
                                  }
                                >
                                  <input
                                    id={`${id}-${p.id}-gate`}
                                    aria-label={`Vims gate template for ${p.name}`}
                                    autoComplete="off"
                                    spellCheck={false}
                                    value={String(values[keyGate(p.id)])}
                                    disabled={!hostAccess.editable}
                                    onChange={(e) => set(p.id, keyGate(p.id), e.target.value)}
                                    className={`${field} font-mono`}
                                  />
                                </Row>
                                <Row label="Vims login" help="The login Vims runs act as, written when Overflow to Vims is turned on from the Vims integration's login. It is not edited here." note={note?.vimsLogin && <p className="mt-1 text-xs text-red-400">{note.message}</p>}>
                                  {savedHost.login === "" ? (
                                    <span data-testid="vims-login" className="text-xs text-neutral-500">
                                      written when Overflow to Vims is turned on
                                    </span>
                                  ) : (
                                    <span data-testid="vims-login" className="font-mono text-sm text-neutral-300">
                                      {savedHost.login}
                                    </span>
                                  )}
                                </Row>
                          </div>
                        </td>
                      </tr>
                    )}
                    {saved && (
                      <MergeQueueBlock
                        project={p}
                        stored={saved.merge_queue ?? "off"}
                        mode={String(values[keyMergeQueue(p.id)])}
                        releaseManager={values[keyReleaseManager(p.id)] === true}
                        locked={factoryReason}
                        marksOf={(key) => ({ changed: isChanged(key), stale: isStale(key) })}
                        noteFor={noteFor}
                        onChange={(key, value) => set(p.id, key, value)}
                      />
                    )}
                    {onGithub(p.repo) && (
                      <tr>
                        <td colSpan={7} className="px-3 pb-3">
                          <FactoryConfigBlock project={p} own={saved} fleet={state.settings.factory ?? FACTORY_DEFAULTS} />
                        </td>
                      </tr>
                    )}
          </tbody>
        </table>
      </section>
    );
  };

  return (
    <>
      {projects.length > 0 && !selectedProject && (
        <>
          <div className="flex flex-wrap items-center gap-x-6 gap-y-3">
            <h3 className="text-[20px] font-semibold text-(--set-text)">{`${projects.length} ${projects.length === 1 ? "project" : "projects"}`}</h3>
            {context && <span className="text-sm text-(--set-muted)">{`${projects.length - overridden} ${projects.length - overridden === 1 ? "uses" : "use"} every default · ${overridden} ${overridden === 1 ? "has overrides" : "have overrides"}`}</span>}
            <span className="ml-auto flex items-center gap-3 max-sm:ml-0 max-sm:w-full">
              <span className="text-sm text-(--set-muted)">Default GitHub login</span>
              <span className="w-64 min-w-0 max-sm:flex-1">{defaultControl("login", "Default GitHub login")}</span>
            </span>
          </div>
          <div className="text-right max-sm:text-left">{storedLogins.length === 0 && loginHint(defaults.login)}</div>
          {[...new Set(SETTINGS.map((setting) => lockOf(setting, true)))].map((reason) => <LockedReason key={reason ?? ""} reason={reason} className="mt-2 text-right max-sm:text-left" />)}
          {fleetRefusal && (
            <p role="alert" className="mt-2 text-xs text-(--set-err)">
              {fleetRefusal.message}
            </p>
          )}
          <div className="@container mt-5 overflow-hidden rounded-xl border border-(--set-border) bg-(--set-card)">
            <div className="grid grid-cols-2 gap-3 border-b border-(--set-border) bg-(--set-accent-wash) px-5 py-5 @xl:grid-cols-4 @4xl:flex @4xl:items-end">
              <div className="col-span-full min-w-0 flex-1 self-center">
                <p className="flex items-center gap-2.5 text-[18px] font-semibold text-(--set-text)">
                  <StackIcon />
                  All projects
                </p>
                <p className="mt-1.5 text-[13px] text-(--set-muted)">Select a project to edit its settings.</p>
              </div>
              {COLUMNS.map((setting) => (
                <div key={setting} className="min-w-0 @4xl:w-36 @4xl:shrink-0 @4xl:px-1">
                  <p className="mb-1.5 text-[13px] font-medium text-(--set-muted)">{SETTING_LABEL[setting]}</p>
                  {defaultControl(setting, `${SETTING_LABEL[setting]} for all projects`)}
                </div>
              ))}
              <span className="hidden w-16 shrink-0 @4xl:block" />
            </div>
            <div className="divide-y divide-(--set-border)">{projects.map((p) => projectLine(p, false, () => setSelected(p.id), false))}</div>
          </div>
          <div className="mt-4 flex flex-wrap items-center gap-x-6 gap-y-2 text-[13px] text-(--set-muted)">
            <span className="flex items-center gap-2">
              <Mark shown="" />
              Uses default
            </span>
            <span className="flex items-center gap-2">
              {branchIcon}
              Project override
            </span>
          </div>
          <p className="mt-4 text-xs text-(--set-dim)">{PRIORITY_LINE}</p>
        </>
      )}
      {selectedProject && (
        <>
          <nav aria-label="Breadcrumb" className="flex items-center gap-3 text-[15px]">
            <button type="button" onClick={() => setSelected(undefined)} className="flex items-center gap-2 font-medium text-(--set-accent-text) hover:underline">
              <span aria-hidden>←</span>
              All projects
            </button>
            <span className="text-(--set-dim)">/</span>
            <span className="font-semibold text-(--set-text)">{selectedProject.name}</span>
          </nav>
          <div className="@container mt-5">
          <div className="grid overflow-hidden rounded-xl border border-(--set-border) bg-(--set-card) @min-[60rem]:grid-cols-[17rem_minmax(0,1fr)] @min-[80rem]:grid-cols-[22rem_minmax(0,1fr)]">
            <div className="hidden border-r border-(--set-border) @min-[60rem]:block">
              <button type="button" onClick={() => setSelected(undefined)} className="block w-full border-b border-(--set-border) bg-(--set-accent-wash) px-5 py-5 text-left hover:bg-(--set-accent-wash)/80">
                <span className="flex items-center gap-2.5 text-[18px] font-semibold text-(--set-text)">
                  <StackIcon />
                  All projects
                </span>
                <span className="mt-1.5 block text-[13px] text-(--set-muted)">Return to shared defaults</span>
              </button>
              <div className="divide-y divide-(--set-border)">{projects.map((p) => projectLine(p, p.id === selectedProject.id, () => setSelected(p.id), true))}</div>
            </div>
            {detail(selectedProject)}
          </div>
          </div>
        </>
      )}
      <ReviewBar changes={reviewLines(changes, projects, followers)} onSave={save} onDiscard={discard} stale={stale} onLook={look} />
    </>
  );
}

function AllowedMachines({ label, choices, chosen, line, disabled, onChange }: { label: string; choices: AllowedChoice[]; chosen: string[]; line: string; disabled: boolean; onChange: (ids: string[]) => void }) {
  return (
    <div>
      <p data-testid="allowed-machines" className="text-sm break-words text-neutral-200">
        {line}
      </p>
      <div role="group" aria-label={label} className="mt-2 flex flex-wrap gap-x-4 gap-y-1.5">
        {choices.map((choice) => (
          <label key={choice.id} className="flex min-w-0 items-center gap-1.5 text-xs text-neutral-300">
            <input
              type="checkbox"
              checked={chosen.includes(choice.id)}
              disabled={disabled}
              onChange={(e) => onChange(e.target.checked ? [...chosen, choice.id] : chosen.filter((id) => id !== choice.id))}
              className="accent-(--set-accent)"
            />
            <span className="min-w-0 break-words">{choice.label}</span>
          </label>
        ))}
      </div>
    </div>
  );
}

async function readQueueGate(project: string): Promise<Required<MergeQueueGate>> {
  const json = await get(`/api/projects/${project}/merge-queue`);
  return {
    open: json.open === true,
    waits_for: Array.isArray(json.waits_for) ? json.waits_for.filter((name: unknown): name is string => typeof name === "string") : [],
    refused: typeof json.refused === "string" ? json.refused : "",
  };
}

function MergeQueueBlock({
  project,
  stored,
  mode,
  releaseManager,
  locked,
  marksOf,
  noteFor,
  onChange,
}: {
  project: Project;
  stored: MergeQueue;
  mode: string;
  releaseManager: boolean;
  locked: string | undefined;
  marksOf: (key: string) => { changed: boolean; stale: boolean };
  noteFor: (key: string) => ReactNode;
  onChange: (key: string, value: boolean | string) => void;
}) {
  const id = useId();
  const gate = useQuery({ queryKey: ["merge-queue", project.id], queryFn: () => readQueueGate(project.id), retry: false }).data;
  const modeKey = keyMergeQueue(project.id);
  if (gate === undefined) return null;
  if (!gate.open) {
    if (stored === "off") return null;
    return (
      <tr className="bg-neutral-900/70">
        <td colSpan={7} className="px-3 pb-3">
          <Row
            label="Merges through its queue"
            help="This build has no merge queue yet. While this is on, Foundry merges none of this project's pull requests."
            htmlFor={`${id}-stored`}
            {...marksOf(modeKey)}
            note={
              <>
                {noteFor(modeKey)}
                <LockedReason reason={locked} />
              </>
            }
          >
            <Switch id={`${id}-stored`} label={`Merges through its queue for ${project.name}`} checked={mode !== "off"} disabled={locked !== undefined} onChange={(next) => onChange(modeKey, next ? stored : "off")} />
          </Row>
        </td>
      </tr>
    );
  }
  const onlyOff = gate.waits_for.length > 0 || gate.refused !== "";
  const managerKey = keyReleaseManager(project.id);
  return (
    <tr className="bg-neutral-900/70">
      <td colSpan={7} className="px-3 pb-3">
        <div data-testid="merge-queue-block" className="mt-1 border-t border-neutral-800 pt-3">
          <h4 className="text-xs font-semibold tracking-wide text-neutral-400 uppercase">Merge queue</h4>
          <Row
            label="Mode"
            help="When I press: only a person's press adds a pull request to the queue. Automatic: a ready pull request joins by itself."
            htmlFor={`${id}-mode`}
            {...marksOf(modeKey)}
            note={
              <>
                {gate.waits_for.length > 0 && <p className="mt-1 text-xs text-amber-300">Waits for {gate.waits_for.join(", ")} to update.</p>}
                {gate.refused !== "" && <p className="mt-1 text-xs text-amber-300">{gate.refused}</p>}
                {mode === "auto" && (
                  <p className="mt-1 text-xs text-neutral-400">
                    Still waits for a person: a protected path, a criterion that needs a person, an instructor&apos;s words, and a finding settled by a ruling.
                  </p>
                )}
                {noteFor(modeKey)}
                <LockedReason reason={locked} />
              </>
            }
          >
            <select id={`${id}-mode`} aria-label={`Merge queue for ${project.name}`} value={mode} disabled={locked !== undefined} onChange={(e) => onChange(modeKey, e.target.value)} className={`${inlineField} font-sans text-xs`}>
              {MERGE_QUEUES.map((o) => (
                <option key={o.value} value={o.value} disabled={onlyOff && o.value !== "off"}>
                  {o.label}
                </option>
              ))}
            </select>
          </Row>
          <Row
            label="Release Manager orders the queue"
            help="The Release Manager decides the order of the pull requests that wait. Off leaves the order to the queue's rules."
            htmlFor={`${id}-manager`}
            {...marksOf(managerKey)}
            note={
              <>
                {noteFor(managerKey)}
                <LockedReason reason={locked} />
              </>
            }
          >
            <Switch id={`${id}-manager`} label={`Release Manager orders the queue for ${project.name}`} checked={releaseManager} disabled={locked !== undefined} onChange={(next) => onChange(managerKey, next)} />
          </Row>
        </div>
      </td>
    </tr>
  );
}

const configPath = (project: string) => `/api/projects/${project}/factory-config`;

const problemLine = (problem: ConfigProblem) => (problem.field ? `${problem.field}: ${problem.message}` : problem.message);

const isProblem = (value: unknown): value is ConfigProblem => typeof value === "object" && value !== null && typeof (value as ConfigProblem).message === "string";

const isLimit = (value: unknown): value is ConfigLimit => {
  if (typeof value !== "object" || value === null) return false;
  const limit = value as ConfigLimit;
  return typeof limit.key === "string" && typeof limit.value === "number" && typeof limit.default === "boolean";
};

const unanswered = "the answer did not arrive, so a pull request may have been opened: look for a foundry/config-* branch and its pull request on GitHub before proposing again";

const unnamed = "the answer did not name the pull request it opened: look for a foundry/config-* branch and its pull request on GitHub before proposing again";

class ConfigRefusal extends Error {
  readonly lines: string[];
  readonly status: number | undefined;
  readonly reason: string | undefined;
  constructor(lines: string[], status: number | undefined, reason?: string) {
    super(lines.join("\n"));
    this.lines = lines;
    this.status = status;
    this.reason = reason;
  }
  get mayHaveRun() {
    return this.reason === "may_have_run" || this.status === undefined || (this.status >= 500 && this.status !== 503);
  }
}

const mayHaveRun = (error: Error | null) => error instanceof ConfigRefusal && error.mayHaveRun;

type Proposal = { text: string; head: string };

type Proposing = Pick<MutationState<ConfigProposed, Error, Proposal>, "status" | "data" | "error" | "variables">;

const proposeKey = (project: string) => ["factory-config-propose", project];

async function readFactoryConfig(project: string): Promise<FactoryConfig> {
  const json = await get(configPath(project));
  if (typeof json.text !== "string" || typeof json.head !== "string" || typeof json.branch !== "string") throw new Error("This daemon gives no factory config.");
  return {
    text: json.text,
    head: json.head,
    branch: json.branch,
    errors: Array.isArray(json.errors) ? json.errors.filter(isProblem) : [],
    ...(json.arbiter_set === true ? { arbiter_set: true } : {}),
    ...(Array.isArray(json.limits) ? { limits: json.limits.filter(isLimit) } : {}),
    ...(Array.isArray(json.merge_notes) ? { merge_notes: json.merge_notes.filter((note: unknown): note is string => typeof note === "string") } : {}),
  };
}

async function proposeFactoryConfig(project: string, proposal: Proposal): Promise<ConfigProposed> {
  let answer: Awaited<ReturnType<typeof post>>;
  try {
    answer = await post(configPath(project), proposal);
  } catch {
    throw new ConfigRefusal([unanswered], undefined);
  }
  const { status, json } = answer;
  if (status === 200) {
    if (typeof json.url !== "string" || typeof json.number !== "number") throw new ConfigRefusal([unnamed], status, "may_have_run");
    return { url: json.url, number: json.number };
  }
  const problems = Array.isArray(json.errors) ? json.errors.filter(isProblem) : [];
  const refusal = refusedBy(status, json);
  throw new ConfigRefusal(problems.length > 0 ? problems.map(problemLine) : [refusal.message], status, refusal.reason);
}

function FactoryConfigBlock({ project, own, fleet }: { project: Project; own: ProjectFactory | undefined; fleet: FactorySettings }) {
  const read = useQuery({
    queryKey: ["factory-config", project.id],
    queryFn: () => readFactoryConfig(project.id),
    retry: false,
    gcTime: 0,
    staleTime: Infinity,
    refetchOnMount: "always",
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  return (
    <>
      <InEffect project={project} own={own} fleet={fleet} loaded={read.data} />
      <div data-testid="factory-config-block" className="mt-3 border-t border-neutral-800 pt-3">
        <h4 className="text-xs font-semibold tracking-wide text-neutral-400 uppercase">Factory config</h4>
        {read.isError && (
          <p role="alert" className="mt-2 text-xs text-red-400">
            {read.error.message}
          </p>
        )}
        {read.data ? (
          <ConfigEditor project={project} loaded={read.data} onMoved={() => void read.refetch()} />
        ) : (
          read.isPending && <p className="mt-2 text-xs text-neutral-500">Loading…</p>
        )}
      </div>
    </>
  );
}

const effectTerm = "text-neutral-400";
const effectTag = "ml-2 rounded border border-neutral-700 px-1 text-[10px] tracking-wide text-neutral-400 uppercase";

function InEffect({ project, own, fleet, loaded }: { project: Project; own: ProjectFactory | undefined; fleet: FactorySettings; loaded: FactoryConfig | undefined }) {
  const build = fleet.codex ?? { model: own?.model || fleet.model, effort: own?.effort || fleet.effort };
  const from = { model: !fleet.codex && own?.model ? "project" : "fleet", effort: !fleet.codex && own?.effort ? "project" : "fleet" };
  const heading = useId();
  return (
    <section aria-labelledby={heading} data-testid="in-effect-block" className="mt-1 border-t border-neutral-800 pt-3">
      <h4 id={heading} className="text-xs font-semibold tracking-wide text-neutral-400 uppercase">
        In effect
      </h4>
      <dl className="mt-2 grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1 text-xs">
        <div className="contents">
          <dt className={effectTerm}>
            <Link to="/settings/$category" params={{ category: "factory" }} className="text-sky-400 hover:underline">
              Factory
            </Link>
          </dt>
          <dd className="text-neutral-200">
            <span className="font-mono">{build.model}</span>
            {from.model !== from.effort && <span className={effectTag}>{from.model}</span>}
            <span className="font-mono">{` · ${build.effort}`}</span>
            <span className={effectTag}>{from.effort}</span>
          </dd>
        </div>
        <div className="contents">
          <dt className={effectTerm}>
            <Link to="/settings/$category" params={{ category: "factory" }} className="text-sky-400 hover:underline">
              Director
            </Link>
          </dt>
          <dd className="text-neutral-200">
            <span className="font-mono">{`${DIRECTOR_MODEL} · ${fleet.effort}`}</span>
          </dd>
        </div>
        {loaded?.limits?.map((limit) => (
          <div key={limit.key} className="contents">
            <dt className={`${effectTerm} font-mono`}>{limit.key}</dt>
            <dd className="text-neutral-200">
              <span className="font-mono">{limit.value}</span>
              {limit.default && <span className={effectTag}>default</span>}
            </dd>
          </div>
        ))}
        {loaded && (
          <div className="contents">
            <dt className={effectTerm}>Config</dt>
            <dd>
              {loaded.errors.length === 0 ? (
                <span className="text-emerald-400">Loads</span>
              ) : (
                <div className="text-amber-300">
                  <p>This config does not load:</p>
                  <ul aria-label={`Errors in the factory config for ${project.name}`} className="mt-1 space-y-0.5 font-mono">
                    {loaded.errors.map((problem, i) => (
                      <li key={i}>{problemLine(problem)}</li>
                    ))}
                  </ul>
                </div>
              )}
            </dd>
          </div>
        )}
      </dl>
      {loaded?.arbiter_set && (
        <p className="mt-2 text-xs text-neutral-400">
          <code>factory.arbiter</code> is ignored. Turn rulings on in Settings → Director.
        </p>
      )}
      {loaded?.merge_notes?.map((note, i) => (
        <p key={i} className="mt-2 text-xs text-neutral-400">
          {note}
        </p>
      ))}
    </section>
  );
}

function ConfigEditor({ project, loaded, onMoved }: { project: Project; loaded: FactoryConfig; onMoved: () => void }) {
  const [text, setText] = useState(loaded.text);
  const [seen, setSeen] = useState(loaded);
  const [held, setHeld] = useState<string | undefined>(undefined);
  const [changed, setChanged] = useState<FactoryConfig | undefined>(undefined);
  if (seen !== loaded) {
    setSeen(loaded);
    if (text === seen.text) setText(loaded.text);
    else if (loaded.text !== seen.text) {
      setChanged(loaded);
      setHeld(text);
    }
  }
  const mutationKey = proposeKey(project.id);
  const propose = useMutation({
    mutationKey,
    gcTime: Infinity,
    mutationFn: (proposal: Proposal) => proposeFactoryConfig(project.id, proposal),
    onSuccess: () => {
      setHeld(undefined);
      setChanged(undefined);
    },
    onError: (error) => {
      if (error instanceof ConfigRefusal && error.status === 409 && !error.mayHaveRun) onMoved();
    },
  });
  const proposals = useMutationState<Proposing>({ filters: { mutationKey }, select: ({ state }) => state as Proposing });
  const latest = proposals.at(-1);
  const opened = new Set(proposals.filter((p) => p.status === "success" || mayHaveRun(p.error)).map((p) => p.variables?.text));
  const lasting = latest && (latest.status === "pending" || latest.status === "success" || (latest.status === "error" && mayHaveRun(latest.error)));
  const shown: Proposing | undefined = propose.status !== "idle" ? propose : lasting ? latest : undefined;
  const refusal = shown?.error ? (shown.error instanceof ConfigRefusal ? shown.error.lines : [shown.error.message]) : [];
  return (
    <>
      <textarea
        aria-label={`Factory config for ${project.name}`}
        autoComplete="off"
        spellCheck={false}
        rows={16}
        value={text}
        onChange={(e) => setText(e.target.value)}
        className={`${field} font-mono text-xs`}
      />
      {refusal.length > 0 && (
        <ul role="alert" className="mt-1 space-y-0.5 text-xs text-red-400">
          {refusal.map((line, i) => (
            <li key={i}>{line}</li>
          ))}
        </ul>
      )}
      {changed === loaded && (
        <div className="mt-1 text-xs text-amber-300">
          <p>{`The config on ${loaded.branch} changed since you read it, and your edit does not have those changes. Propose change waits until you edit it again. It now reads:`}</p>
          <pre aria-label={`Factory config on ${loaded.branch}`} className="mt-1 max-h-64 overflow-auto rounded border border-neutral-800 bg-neutral-950 p-2 font-mono whitespace-pre text-neutral-300">
            {loaded.text}
          </pre>
        </div>
      )}
      {shown?.status === "success" && shown.data && (
        <p className="mt-1 flex items-center gap-1.5 text-xs text-neutral-300">
          <span>Pull request opened:</span>
          <PrLink url={shown.data.url} number={shown.data.number} />
        </p>
      )}
      <div className="mt-2 flex justify-end">
        <button
          type="button"
          disabled={text === loaded.text || shown?.status === "pending" || text === held || opened.has(text)}
          onClick={() => propose.mutate({ text, head: loaded.head })}
          className={primaryButton}
        >
          Propose change
        </button>
      </div>
    </>
  );
}

function ChildRows({ status, machines, name }: { status: FactoryStatus | undefined; machines: MachineView[]; name: (id: string) => string }) {
  const runs = status?.runs ?? [];
  const held = status?.held_up ?? [];
  const empty = !status ? "No status yet." : runs.length === 0 && held.length === 0 ? "No runs right now." : undefined;
  if (empty) {
    return (
      <tr data-child="" className={childRow}>
        <td className="@max-3xl:hidden" />
        <td colSpan={6} className={`${treeCell} text-neutral-500`}>
          {empty}
        </td>
      </tr>
    );
  }
  return (
    <>
      {runs.map((run) => {
        const parts = runParts(run);
        const pr = run.pr_url;
        const number = prNumber(pr);
        return (
          <tr key={run.run} data-child="" className={childRow}>
            <td className="@max-3xl:hidden" />
            <td className={treeCell}>
              <p className="break-words text-neutral-200">{run.title}</p>
              <p className="text-neutral-500">{parts ? <Issue number={parts.issue} repo={parts} /> : <span>{run.run}</span>}</p>
            </td>
            <td className={`${childCell} break-words font-mono`}>
              <RunPlace run={run} name={name} />
            </td>
            <td className={`${childCell} text-sky-300`}>{run.step}</td>
            <td className={childCell}>{run.minutes_used} min</td>
            <td className={childCell}>{pr && number !== undefined && <PrLink url={pr} number={number} />}</td>
            <td className={`${childCell} text-right`}>
              <RunWorkspace run={run} machines={machines}>
                ↗
              </RunWorkspace>
            </td>
          </tr>
        );
      })}
      {held.map((item) => {
        const parts = runParts(item);
        const number = prNumber(item.pr_url ?? undefined);
        const stuck = item.kind === "stuck";
        return (
          <tr key={item.run} data-child="" className={childRow}>
            <td className="@max-3xl:hidden" />
            <td className={treeCell}>
              {item.title && <p className="break-words text-neutral-200">{item.title}</p>}
              <p className="text-neutral-500">{parts ? <Issue number={parts.issue} repo={parts} /> : <span>{item.run}</span>}</p>
            </td>
            <td className={`${childCell} break-words font-mono`}>{item.machine ? heldPlace(item.machine, name) : "—"}</td>
            <td className={`${childCell} ${stuck ? "text-red-400" : "text-amber-300"}`}>{stuck ? "stuck" : "needs info"}</td>
            <td className={childCell} />
            <td className={childCell}>
              <div className="flex min-w-0 items-center gap-2">
                {item.pr_url && number !== undefined && <PrLink url={item.pr_url} number={number} />}
                <span title={item.reason} className="line-clamp-3 min-w-0 break-words text-neutral-400">
                  {item.reason}
                </span>
              </div>
            </td>
            <td className={`${childCell} text-right`}>
              <WorkspaceLink workspaces={item.workspaces} sessions={item.sessions} machines={machines} missing="workspace not here">
                ↗
              </WorkspaceLink>
            </td>
          </tr>
        );
      })}
    </>
  );
}

export function RemoveButtons({ project, removal }: { project: Project; removal: Removal }) {
  const { confirming, setConfirming, remove } = removal;
  return confirming === project.id ? (
    <>
      <button type="button" onClick={() => setConfirming(null)} disabled={remove.isPending} className={button}>
        Cancel
      </button>
      <button type="button" onClick={() => remove.mutate(project.id)} disabled={remove.isPending} className={dangerButton}>
        Remove from every machine
      </button>
    </>
  ) : (
    <button
      type="button"
      onClick={() => {
        remove.reset();
        setConfirming(project.id);
      }}
      disabled={remove.isPending}
      aria-label={`Remove ${project.name}`}
      className={button}
    >
      Remove
    </button>
  );
}

export function RemoveRefusal({ project, removal }: { project: Project; removal: Removal }) {
  const { remove } = removal;
  if (!remove.isError || remove.variables !== project.id) return null;
  return (
    <p role="alert" className="mt-1 text-xs text-red-400">
      {remove.error.message}
    </p>
  );
}

function RenameForm({ project, renaming }: { project: Project; renaming: Renaming }) {
  const [name, setName] = useState(project.name);
  const { rename, setRenaming } = renaming;
  const save = (event: FormEvent) => {
    event.preventDefault();
    rename.mutate({ id: project.id, name });
  };
  return (
    <form onSubmit={save} className="flex gap-1.5">
      <input aria-label={`Name for ${project.name}`} value={name} onChange={(event) => setName(event.target.value)} autoFocus className={`${inlineField} w-48 font-sans text-xs`} />
      <button type="button" onClick={() => setRenaming(null)} disabled={rename.isPending} className={button}>
        Cancel
      </button>
      <button type="submit" disabled={rename.isPending} className={primaryButton}>
        Save
      </button>
    </form>
  );
}

function RenameRefusal({ project, renaming }: { project: Project; renaming: Renaming }) {
  const { rename } = renaming;
  if (!rename.isError || rename.variables.id !== project.id) return null;
  return (
    <p role="alert" className="mt-1 text-xs text-red-400">
      {rename.error.message}
    </p>
  );
}

export function AddProjectForm({
  onAdded,
  className,
  heading,
  nameRef,
  children,
}: {
  onAdded: (id: string) => void;
  className: string;
  heading?: ReactNode;
  nameRef?: Ref<HTMLInputElement>;
  children?: ReactNode;
}) {
  const [name, setName] = useState("");
  const [repo, setRepo] = useState("");
  const pendingId = useRef<string | null>(null);
  const add = useMutation({
    mutationFn: addProject,
    onSuccess: (id) => {
      setName("");
      setRepo("");
      pendingId.current = null;
      onAdded(id);
    },
  });
  const ready = name.trim() !== "" && repo.trim() !== "" && !add.isPending;

  const typed = (set: (value: string) => void) => (value: string) => {
    pendingId.current = null;
    if (add.isError) add.reset();
    set(value);
  };

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!ready) return;
    pendingId.current ??= newId();
    add.mutate({ name: name.trim(), repo: repo.trim(), id: pendingId.current });
  };

  return (
    <form onSubmit={submit} className={`${className} space-y-3`}>
      {heading}
      <label className="block text-xs text-neutral-400">
        Name
        <input ref={nameRef} name="name" autoComplete="off" spellCheck={false} value={name} onChange={(e) => typed(setName)(e.target.value)} placeholder="foundry" className={field} />
      </label>
      <label className="block text-xs text-neutral-400">
        Repo URL
        <input
          name="repo"
          autoComplete="off"
          spellCheck={false}
          value={repo}
          onChange={(e) => typed(setRepo)(e.target.value)}
          placeholder="https://github.com/org/repo"
          className={`${field} font-mono`}
        />
      </label>
      {add.isError && (
        <p role="alert" className="text-xs text-red-400">
          {add.error.message}
        </p>
      )}
      <div className="flex justify-end gap-2">
        {children}
        <button type="submit" disabled={!ready} className={primaryButton}>
          Add
        </button>
      </div>
    </form>
  );
}
