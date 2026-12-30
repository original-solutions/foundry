import { useMutation, useMutationState, useQuery, useQueryClient, type MutationState } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Popover } from "radix-ui";
import { Fragment, useId, useRef, useState, type FC, type FormEvent, type ReactNode, type Ref } from "react";
import { ApiError, get, post, refused as refusedBy, type FactoryStatus, type Priority, type UnendedRun, type Project, type ProjectFactory, type ProjectHost, type RunParts } from "./api";
import { useComposerDrafts } from "./composerDraft";
import { coverage } from "./coverage";
import { PrLink } from "./FactoryMark";
import { Issue, RunPlace, RunWorkspace, WorkspaceLink } from "./FactoryRun";
import { FACTORY_OFF, factoryKey, keepAnswer, prNumber, runParts, stillKept, useProjectFactory, type KeptAnswer } from "./factory";
import { machineName, type MachineView } from "./fleet";
import { DIRECTOR_MODEL, FACTORY_DEFAULTS } from "./generated/limits";
import type { ConfigLimit, ConfigProblem, ConfigProposed, FactoryConfig, MergeQueueGate } from "./generated/rest";
import type { FactorySettings, MergeQueue } from "./generated/wire";
import { button, dangerButton, field, inlineField, Modal, primaryButton } from "./Modal";
import { integrationOf, onGithub } from "./integrations";
import { localTimes } from "./localTimes";
import { addProject, factoryReads, factoryRefusalField, factorySwitch, hostRefusalField, overflowReads, overflowSwitch, newId, parseLogins, pausedHostBlocks, saveProjectFactory, saveProjectHost, showLogins, useRemoval, useRenaming, type HostField, type Removal, type Renaming } from "./projectApi";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { actingCoordinator, settingAccess } from "./settingAccess";
import { LockedReason } from "./SettingsFactory";
import { changeMark, Page, pageAction, Row, type PageProps } from "./SettingsRow";
import { Switch } from "./Switch";

type Values = Record<string, boolean | string>;

const keyOn = (id: string) => `${id}:on`;
const keyLogins = (id: string) => `${id}:logins`;
const keyPriority = (id: string) => `${id}:priority`;
const keyDirector = (id: string) => `${id}:director`;
const keyMachines = (id: string) => `${id}:machines`;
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
const factoryKeys = (id: string) => [keyOn(id), keyLogins(id), keyPriority(id), keyDirector(id), keyMachines(id), ...queueKeys(id)];
const hostKeys = (id: string) => [keyVims(id), keyTemplate(id), keyGate(id)];

interface HostView {
  on: boolean;
  paused: boolean;
  login: string;
  template: string;
  gate_template: string;
}
const hostView = (h: ProjectHost | undefined): HostView => ({ on: h?.on === true, paused: h?.paused === true, login: h?.login ?? "", template: h?.template ?? "", gate_template: h?.gate_template ?? "" });

const HELP = {
  factory: "Build this project's labelled issues. Off stops new claims. Runs already going carry on.",
  priority: "A free machine goes to the project furthest below its share. High takes about twice Normal's share, and Low about half.",
  logins:
    "The factory claims issues as the first of these logins the coordinator holds a token for; the others stand in. Where the repo owner's GitHub App is installed on the repo, the factory's own GitHub calls go through the App. Separate logins with commas or spaces. Blank takes the coordinator's default.",
  director:
    "Only for rulings on review-gate findings: the GitHub login the Director posts them under. Answers and retries need no login. It needs write access to the repo. It must not be one of the project's GitHub logins or an instructor.",
  machines: "Only these machines build this project and run its gate. When none of them can take an issue, it waits, and it does not overflow to Vims. A run already going keeps its machine.",
};
const PRIORITY_LINE = "Priority: a free machine goes to the project furthest below its share. High takes about twice Normal's share, and Low about half.";

const headCell = "px-3 py-2 font-medium";
const childRow = "bg-neutral-950 text-xs text-neutral-300";
const childCell = "px-3 py-1.5 align-top";
const treeCell = "border-l border-neutral-700 py-1.5 pr-3 pl-4 align-top";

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
  };
}

function flatHost(id: string, h: HostView): Values {
  return { [keyVims(id)]: overflowReads(h) || (h.on ? "paused" : false), [keyTemplate(id)]: h.template, [keyGate(id)]: h.gate_template };
}

function fieldsOf(projects: Project[], vimsIds: Set<string>, allowed: (value: boolean | string) => string): Field<Values>[] {
  const onOff = (v: boolean | string) => (v ? "on" : "off");
  return projects.flatMap((p) => [
    { key: keyOn(p.id), label: `${p.name} factory`, show: onOff },
    { key: keyLogins(p.id), label: `${p.name} logins`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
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
  ]);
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
  return (
    <Page
      title="Projects"
      intro="A project is a repo and a name, shared by every machine. A machine clones it the first time it hosts a workspace for it."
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
  const factoryReason = factoryAccess.editable ? undefined : factoryAccess.reason;
  const hostReason = hostAccess.editable ? undefined : hostAccess.reason;
  const client = useQueryClient();
  const id = useId();
  const [refused, setRefused] = useState<Record<string, ProjectRefusal>>({});
  const [answered, setAnswered] = useState<Record<string, KeptAnswer>>({});
  const [answeredHost, setAnsweredHost] = useState<Record<string, { value: HostView; seq: number }>>({});
  const removal = useRemoval();
  const renaming = useRenaming();
  const [open, setOpen] = useState<Set<string>>(() => new Set());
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
  const now: Values = {};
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
    if (!factoryAccess.editable && factoryKeys(projectId).includes(key)) return;
    if (!hostAccess.editable && hostKeys(projectId).includes(key)) return;
    setRefused((r) => Object.fromEntries(Object.entries(r).filter(([id]) => id !== projectId)));
    draft.set({ [key]: value });
  };

  const discard = () => {
    draft.discard();
    setRefused({});
  };

  const save = async (): Promise<Refusal[]> => {
    const changed = projects.filter((p) => changes.some((c) => c.key.startsWith(`${p.id}:`)));
    const sent = { ...edits };
    const land = send(changed.flatMap((p) => [...factoryKeys(p.id), ...hostKeys(p.id)]).filter((key) => key in sent));
    type Outcome = { factory?: ProjectFactory; host?: HostView; refusal?: ProjectRefusal };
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
            },
            changes.some((c) => c.key === keyPriority(p.id)) ? (String(values[keyPriority(p.id)]) as Priority) : undefined,
            { priority: String(now[keyPriority(p.id)]) as Priority, director: String(now[keyDirector(p.id)]), merge_queue: String(now[keyMergeQueue(p.id)]) as MergeQueue, machines: splitIds(now[keyMachines(p.id)]) },
          );
          return true;
        } catch (e) {
          const field = factoryRefusalField(e instanceof ApiError ? e.field : undefined);
          const edited = factoryKeys(p.id).filter((key) => key in sent);
          const key = field ? { logins: keyLogins, on: keyOn, paused: keyOn, priority: keyPriority, director: keyDirector, merge_queue: keyMergeQueue, release_manager: keyReleaseManager, machines: keyMachines }[field](p.id) : edited.includes(keyLogins(p.id)) ? keyLogins(p.id) : (edited[0] ?? keyOn(p.id));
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
    const refusals: Refusal[] = [];
    const nextRefused: Record<string, ProjectRefusal> = {};
    const kept: Record<string, ProjectFactory> = {};
    const keptHost: Record<string, HostView> = {};
    const landed: Values = {};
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
    land(landed);
    if (Object.keys(kept).length > 0) void client.invalidateQueries({ queryKey: factoryKey });
    return refusals;
  };

  const toggle = (projectId: string) =>
    setOpen((o) => {
      const next = new Set(o);
      if (next.has(projectId)) next.delete(projectId);
      else next.add(projectId);
      return next;
    });

  return (
    <>
      {projects.length > 0 && (
        <>
          <div className="mt-4 overflow-x-auto rounded-lg border border-neutral-800">
            <table className="w-full min-w-[44rem] table-fixed border-collapse text-left text-sm">
              <colgroup>
                <col className="w-9" />
                <col />
                <col className="w-24" />
                <col className="w-24" />
                <col />
                <col />
                <col className="w-28" />
              </colgroup>
              <thead className="text-xs text-neutral-400">
                <tr className="border-b border-neutral-800">
                  <td />
                  <th scope="col" className={headCell}>
                    Project
                  </th>
                  <th scope="col" title={HELP.factory} className={headCell}>
                    Factory
                  </th>
                  <th scope="col" title={HELP.priority} className={headCell}>
                    Priority
                  </th>
                  <th scope="col" title={HELP.logins} className={headCell}>
                    GitHub logins
                  </th>
                  <th scope="col" title={HELP.director} className={headCell}>
                    Director
                  </th>
                  <td />
                </tr>
              </thead>
              {projects.map((p) => {
                const saved = savedOf(p.id);
                const savedHost = hostOf(p.id);
                const note = refused[p.id];
                const status = state.factory?.[p.id];
                const unended = note?.runs ? unendedRuns(note.runs, status, nameOf) : [];
                const listRuns = unended.length > 0;
                const isChanged = (key: string) => changes.some((c) => c.key === key);
                const isStale = (key: string) => stale.includes(key);
                const shown = (key: string) => {
                  const v = now[key];
                  return fields.find((f) => f.key === key)?.show?.(v) ?? String(v);
                };
                const noteFor = (key: string) => {
                  const refusal = note?.key === key ? note.message : undefined;
                  if (!refusal && !isStale(key)) return undefined;
                  return (
                    <p className={`mt-1 text-xs ${refusal ? "text-red-400" : "text-amber-300"}`}>
                      {refusal ?? `This changed elsewhere, to ${shown(key)}, since you edited it.`}
                    </p>
                  );
                };
                const cell = (key: string, control: ReactNode, extra?: ReactNode) => {
                  const mark = changeMark({ changed: isChanged(key), stale: isStale(key) });
                  return (
                    <td {...mark.attributes} className={`px-3 py-2.5 align-top ${mark.className}`}>
                      {control}
                      {noteFor(key)}
                      {extra}
                    </td>
                  );
                };
                const inside = [keyMachines(p.id), ...hostKeys(p.id), ...queueKeys(p.id)];
                const forced = inside.some((key) => isChanged(key) || isStale(key)) || note?.vimsLogin === true || (note?.key !== undefined && inside.includes(note.key));
                const isOpen = forced || open.has(p.id);
                const on = Boolean(values[keyOn(p.id)]);
                const overflow = values[keyVims(p.id)] === true;
                const finishing = overflow ? 0 : (status?.runs?.filter((r) => r.host?.kind === "vims").length ?? 0);
                const idle = status?.idle;
                return (
                  <tbody key={p.id} id={`project-${p.id}`} aria-label={p.name} className="border-b border-neutral-800 last:border-b-0">
                    <tr
                      onClick={(e) => {
                        if (!(e.target instanceof Element) || !e.currentTarget.contains(e.target)) return;
                        if (forced || e.target.closest("button,a,input,select,textarea,label")) return;
                        toggle(p.id);
                      }}
                      className={`cursor-pointer ${isOpen ? "bg-neutral-900/70" : "hover:bg-neutral-900/40"}`}
                    >
                      <td className="px-2 py-2.5 align-top">
                        <button type="button" aria-expanded={isOpen} aria-label={`Runs for ${p.name}`} disabled={forced} onClick={() => toggle(p.id)} className="w-5 rounded text-neutral-400 hover:text-neutral-100 disabled:opacity-50">
                          {isOpen ? "⌄" : "›"}
                        </button>
                      </td>
                      <td className="px-3 py-2.5 align-top">
                        <p className="truncate font-medium text-neutral-100" title={p.name}>
                          {p.name}
                        </p>
                        <p className="truncate font-mono text-xs text-neutral-500" title={p.repo}>
                          {p.repo}
                        </p>
                        {saved && <LockedReason reason={factoryReason} />}
                        <RemoveRefusal project={p} removal={removal} />
                        <RenameRefusal project={p} renaming={renaming} />
                        {note && note.key === undefined && !note.vimsLogin && (
                          <p role="alert" className="mt-1 text-xs text-red-400">
                            {note.message}
                          </p>
                        )}
                      </td>
                      {saved ? (
                        <>
                          {cell(
                            keyOn(p.id),
                            <Switch id={`${id}-${p.id}-on`} label={`Factory for ${p.name}`} checked={on} disabled={!factoryAccess.editable} onChange={(next) => set(p.id, keyOn(p.id), next)} />,
                          )}
                          {cell(
                            keyPriority(p.id),
                            <select
                              id={`${id}-${p.id}-priority`}
                              aria-label={`Priority for ${p.name}`}
                              value={String(values[keyPriority(p.id)])}
                              disabled={!factoryAccess.editable}
                              onChange={(e) => set(p.id, keyPriority(p.id), e.target.value)}
                              className={`${inlineField} font-sans text-xs`}
                            >
                              {PRIORITIES.map((o) => (
                                <option key={o.value} value={o.value}>
                                  {o.label}
                                </option>
                              ))}
                            </select>,
                          )}
                          {cell(
                            keyLogins(p.id),
                            <input
                              id={`${id}-${p.id}-login`}
                              aria-label={`GitHub logins for ${p.name}`}
                              autoComplete="off"
                              spellCheck={false}
                              placeholder="default login"
                              value={String(values[keyLogins(p.id)])}
                              disabled={!factoryAccess.editable}
                              onChange={(e) => set(p.id, keyLogins(p.id), e.target.value)}
                              className="w-full rounded border border-transparent bg-transparent px-1.5 py-0.5 font-mono text-xs text-neutral-100 placeholder:text-neutral-600 hover:border-neutral-700 focus:border-neutral-400 focus:bg-neutral-950 focus:outline-none"
                            />,
                            saved.on && saved.logins.map((login) => <CoverageLine key={login} login={login} state={state} machines={machines} />),
                          )}
                          {cell(
                            keyDirector(p.id),
                            <input
                              id={`${id}-${p.id}-director`}
                              aria-label={`Director login for ${p.name}`}
                              autoComplete="off"
                              spellCheck={false}
                              value={String(values[keyDirector(p.id)])}
                              disabled={!factoryAccess.editable}
                              onChange={(e) => set(p.id, keyDirector(p.id), e.target.value)}
                              className="w-full rounded border border-transparent bg-transparent px-1.5 py-0.5 font-mono text-xs text-neutral-100 placeholder:text-neutral-600 hover:border-neutral-700 focus:border-neutral-400 focus:bg-neutral-950 focus:outline-none"
                            />,
                            saved.on && <CoverageLine login={saved.director ?? ""} state={state} machines={machines} readByActing />,
                          )}
                        </>
                      ) : (
                        <td colSpan={4} className="px-3 py-2.5 align-top text-xs text-neutral-500">
                          The factory setting shows once the daemon&apos;s settings arrive.
                        </td>
                      )}
                      <td className="px-2 py-2.5 text-right align-top">
                        <Popover.Root
                          modal={false}
                          onOpenChange={(opened) => {
                            if (!opened) return;
                            removal.setConfirming(null);
                            renaming.setRenaming(null);
                          }}
                        >
                          <Popover.Trigger aria-label={`More for ${p.name}`} className={button}>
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
                      </td>
                    </tr>
                    {isOpen && <ChildRows status={status} machines={machines} name={nameOf} />}
                    {isOpen && saved && (
                      <tr className="bg-neutral-900/70">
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
                    {isOpen && saved && savedHost && (
                      <tr className="bg-neutral-900/70">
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
                    {isOpen && saved && (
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
                    {isOpen && onGithub(p.repo) && (
                      <tr className="bg-neutral-900/70">
                        <td colSpan={7} className="px-3 pb-3">
                          <FactoryConfigBlock project={p} fleet={state.settings.factory ?? FACTORY_DEFAULTS} />
                        </td>
                      </tr>
                    )}
                  </tbody>
                );
              })}
            </table>
          </div>
          <p className="mt-2 text-xs text-neutral-500">{PRIORITY_LINE}</p>
        </>
      )}
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={look} />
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
            help="When I press: only a person's press adds a pull request to the queue. Automatic: a pull request that passed its gate and its review joins by itself."
            htmlFor={`${id}-mode`}
            {...marksOf(modeKey)}
            note={
              <>
                {gate.waits_for.length > 0 && <p className="mt-1 text-xs text-amber-300">Waits for {gate.waits_for.join(", ")} to update.</p>}
                {gate.refused !== "" && <p className="mt-1 text-xs text-amber-300">{gate.refused}</p>}
                {mode === "auto" && (
                  <p className="mt-1 text-xs text-neutral-400">
                    Every pull request that passed its gate and its review joins by itself. Still waits for a person: one in a project with review: off, one taken out of the queue, and one the queue could not merge.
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

function FactoryConfigBlock({ project, fleet }: { project: Project; fleet: FactorySettings }) {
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
      <InEffect project={project} fleet={fleet} loaded={read.data} />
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

function InEffect({ project, fleet, loaded }: { project: Project; fleet: FactorySettings; loaded: FactoryConfig | undefined }) {
  const build = fleet.codex ?? fleet;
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
            <span className="font-mono">{`${build.model} · ${build.effort}`}</span>
            <span className={effectTag}>fleet</span>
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
        <td />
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
            <td />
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
            <td />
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
                <span title={item.reason} className="min-w-0 truncate text-neutral-400">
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
