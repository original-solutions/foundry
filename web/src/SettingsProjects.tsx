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
import type { ConfigProblem, ConfigProposed, FactoryConfig } from "./generated/rest";
import { button, dangerButton, field, inlineField, Modal, primaryButton } from "./Modal";
import { integrationOf, onGithub } from "./integrations";
import { addProject, factoryRefusalField, hostRefusalField, newId, parseLogins, projectHost, saveProjectFactory, saveProjectHost, showLogins, useRemoval, type HostField, type Removal } from "./projectApi";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard } from "./ReviewBar";
import { changeMark, Page, Row, type PageProps } from "./SettingsRow";

type Values = Record<string, boolean | string>;
type Edits = Partial<Values>;

const keyOn = (id: string) => `${id}:on`;
const keyLogins = (id: string) => `${id}:logins`;
const keyPaused = (id: string) => `${id}:paused`;
const keyPriority = (id: string) => `${id}:priority`;
const keyArbiter = (id: string) => `${id}:arbiter`;
const keyVims = (id: string) => `${id}:vims`;
const keyVPause = (id: string) => `${id}:vpause`;
const keyTemplate = (id: string) => `${id}:template`;
const keyGate = (id: string) => `${id}:gate`;

const hostRefusalKey: Record<Exclude<HostField, "login">, (id: string) => string> = { gate: keyGate, template: keyTemplate, fleet: keyOn, vims: keyVims, paused: keyVPause };

interface ProjectRefusal extends Refusal {
  vimsLogin?: true;
  runs?: UnendedRun[];
}

const factoryKeys = (id: string) => [keyOn(id), keyLogins(id), keyPaused(id), keyPriority(id), keyArbiter(id)];
const hostKeys = (id: string) => [keyVims(id), keyVPause(id), keyTemplate(id), keyGate(id)];

interface HostView {
  on: boolean;
  paused: boolean;
  login: string;
  template: string;
  gate_template: string;
}
const hostView = (h: ProjectHost | undefined): HostView => ({ on: h?.on === true, paused: h?.paused === true, login: h?.login ?? "", template: h?.template ?? "", gate_template: h?.gate_template ?? "" });

const HELP = {
  factory: "Build this project's labelled issues.",
  claims: "Stop this project from claiming new issues. Runs already going carry on.",
  priority: "A free machine goes to the project furthest below its share. High takes about twice Normal's share, and Low about half.",
  logins:
    "The factory claims issues as the first of these logins the coordinator holds a token for; the others stand in. Where the repo owner's GitHub App is installed on the repo, the factory's own GitHub calls go through the App. Separate logins with commas or spaces. Blank takes the coordinator's default.",
  arbiter:
    "The GitHub login that rules on a finding the build session disputes, and settles the ones it finds wrong. It must not be one of the project's GitHub logins. The repo's .dw/config.yml turns the arbiter on with factory.arbiter: true.",
};
const PRIORITY_LINE = "Priority: a free machine goes to the project furthest below its share. High takes about twice Normal's share, and Low about half.";

const headCell = "px-3 py-2 font-medium";
const pill = "rounded-full border px-2.5 py-0.5 text-xs";
const childRow = "bg-neutral-950 text-xs text-neutral-300";
const childCell = "px-3 py-1.5 align-top";
const treeCell = "border-l border-neutral-700 py-1.5 pr-3 pl-4 align-top";

const PRIORITIES: { value: Priority; label: string }[] = [
  { value: "high", label: "High" },
  { value: "normal", label: "Normal" },
  { value: "low", label: "Low" },
];

function flat(id: string, f: ProjectFactory): Values {
  return { [keyOn(id)]: f.on, [keyLogins(id)]: showLogins(f.logins), [keyPaused(id)]: f.paused, [keyPriority(id)]: f.priority ?? "normal", [keyArbiter(id)]: f.arbiter ?? "" };
}

function flatHost(id: string, h: HostView): Values {
  return { [keyVims(id)]: h.on, [keyVPause(id)]: h.paused, [keyTemplate(id)]: h.template, [keyGate(id)]: h.gate_template };
}

function fieldsOf(projects: Project[], vimsIds: Set<string>): Field<Values>[] {
  const onOff = (v: boolean | string) => (v ? "on" : "off");
  return projects.flatMap((p) => [
    { key: keyOn(p.id), label: `${p.name} factory`, show: onOff },
    { key: keyLogins(p.id), label: `${p.name} logins`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
    { key: keyArbiter(p.id), label: `${p.name} arbiter`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
    { key: keyPaused(p.id), label: `${p.name} pause claims`, show: onOff },
    { key: keyPriority(p.id), label: `${p.name} priority`, show: (v: boolean | string) => PRIORITIES.find((o) => o.value === v)?.label ?? String(v) },
    ...(vimsIds.has(p.id)
      ? [
          { key: keyVims(p.id), label: `${p.name} vims`, show: onOff },
          { key: keyVPause(p.id), label: `${p.name} vims pause claims`, show: onOff },
          { key: keyTemplate(p.id), label: `${p.name} vims template`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
          { key: keyGate(p.id), label: `${p.name} vims gate template`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
        ]
      : []),
  ]);
}

const without = (from: Edits, keys: string[]): Edits => {
  const out = { ...from };
  for (const key of keys) delete out[key];
  return out;
};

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

const DRAIN_GUIDANCE =
  "These runs end only while this project's Factory is on. In one save, set this project's Pause claims to Paused and turn Factory on. On the Factory view, stop each building run, merge or close each open pull request, and close the issue of any run still in triage (reopen that issue only once Vims is on). Leave stuck and needs-info issues open; the next pass ends those runs. When the Factory view's Building and In review stations show none of this project's runs, turn Factory off and Vims on in one save, leaving Pause claims on Paused. If this list is still here after that save, a run is still open: turn Factory back on and repeat. Once Vims is on, set Pause claims back to Claiming.";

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

function CoverageLine({ login, state, machines }: { login: string; state: PageProps["state"]; machines: MachineView[] }) {
  const found = coverage(login, state.held, machines);
  if (!found) return null;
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
  const parts: [string, string[]][] = [
    ["held on", found.holding],
    ["not on", found.missing],
    ["unknown on", found.unknown],
  ];
  return (
    <p data-testid="coverage" className="mt-1 text-xs text-neutral-400">
      {login.trim()}
      {parts
        .filter(([, ids]) => ids.length > 0)
        .map(([label, ids]) => (
          <Fragment key={label}>
            {" · "}
            {label} <Machines ids={ids} machines={machines} />
          </Fragment>
        ))}
    </p>
  );
}

export const SettingsProjects: FC<PageProps> = ({ state, machines }) => {
  const projects = state.settings.projects;
  const context = useProjectFactory();
  const drafts = useComposerDrafts();
  const [adding, setAdding] = useState(false);
  return (
    <Page
      title="Projects"
      action={
        <Modal
          open={adding}
          onOpenChange={setAdding}
          wide
          trigger={
            <button type="button" className={primaryButton}>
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
      <p className="text-sm text-neutral-400">A project is a repo and a name, shared by every machine. A machine clones it the first time it hosts a workspace for it.</p>
      {projects.length === 0 && <p className="mt-4 text-neutral-500">No projects yet.</p>}
      <Blocks projects={projects} context={context} state={state} machines={machines} />
    </Page>
  );
};

function Blocks({ projects, context, state, machines }: { projects: Project[]; context: Record<string, ProjectFactory> | undefined; state: PageProps["state"]; machines: MachineView[] }) {
  const client = useQueryClient();
  const id = useId();
  const [draft, setDraft] = useState<{ edits: Edits; from: Edits }>({ edits: {}, from: {} });
  const { edits, from } = draft;
  const [refused, setRefused] = useState<Record<string, ProjectRefusal>>({});
  const [answered, setAnswered] = useState<Record<string, KeptAnswer>>({});
  const [answeredHost, setAnsweredHost] = useState<Record<string, { value: HostView; seq: number }>>({});
  const removal = useRemoval();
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

  const fields = fieldsOf(projects, vimsIds);
  const now: Values = {};
  for (const p of projects) {
    const saved = savedOf(p.id);
    if (saved) Object.assign(now, flat(p.id, saved));
    const savedHost = hostOf(p.id);
    if (saved && savedHost) Object.assign(now, flatHost(p.id, savedHost));
  }
  const values = { ...now, ...edits } as Values;
  const loginsKeys = new Set(projects.map((p) => keyLogins(p.id)));
  const trimmed = (v: Values): Values => Object.fromEntries(Object.entries(v).map(([k, x]) => [k, typeof x === "string" ? (loginsKeys.has(k) ? showLogins(parseLogins(x)) : x.trim()) : x]));
  const changes = diff(trimmed(now), trimmed(values), fields);
  const moved = new Set(diff({ ...now, ...from } as Values, now, fields).map((c) => c.key));
  const stale = changes.map((c) => c.key).filter((key) => moved.has(key));
  useLeaveGuard(changes.length > 0);

  const set = (projectId: string, key: string, value: boolean | string) => {
    setRefused((r) => Object.fromEntries(Object.entries(r).filter(([id]) => id !== projectId)));
    const same = diff(trimmed(now), trimmed({ ...now, [key]: value }), fields).length === 0;
    setDraft((d) => (same ? { edits: without(d.edits, [key]), from: without(d.from, [key]) } : { edits: { ...d.edits, [key]: value }, from: { ...d.from, [key]: now[key] } }));
  };

  const discard = () => {
    setDraft({ edits: {}, from: {} });
    setRefused({});
  };

  const look = () => setDraft((d) => ({ ...d, from: { ...d.from, ...Object.fromEntries(stale.map((key) => [key, now[key]])) } }));

  const save = async (): Promise<Refusal[]> => {
    const changed = projects.filter((p) => changes.some((c) => c.key.startsWith(`${p.id}:`)));
    const sent = { ...edits };
    type Outcome = { factory?: ProjectFactory; host?: HostView; refusal?: ProjectRefusal };
    const saveOne = async (p: Project): Promise<Outcome> => {
      const touched = (keys: string[]) => changes.some((c) => keys.includes(c.key));
      const factoryChanged = touched(factoryKeys(p.id));
      const hostChanged = touched(hostKeys(p.id));
      const outcome: Outcome = {};
      const sendFactory = async (): Promise<boolean> => {
        try {
          outcome.factory = await saveProjectFactory(
            p.id,
            {
              on: Boolean(values[keyOn(p.id)]),
              paused: Boolean(values[keyPaused(p.id)]),
              logins: parseLogins(String(values[keyLogins(p.id)])),
              ...(changes.some((c) => c.key === keyArbiter(p.id)) ? { arbiter: String(values[keyArbiter(p.id)]).trim() } : {}),
            },
            changes.some((c) => c.key === keyPriority(p.id)) ? (String(values[keyPriority(p.id)]) as Priority) : undefined,
            String(now[keyPriority(p.id)]) as Priority,
            String(now[keyArbiter(p.id)]),
          );
          return true;
        } catch (e) {
          const field = factoryRefusalField(e instanceof ApiError ? e.field : undefined);
          const edited = factoryKeys(p.id).filter((key) => key in sent);
          const key = field ? { logins: keyLogins, on: keyOn, paused: keyPaused, priority: keyPriority, arbiter: keyArbiter }[field](p.id) : edited.includes(keyLogins(p.id)) ? keyLogins(p.id) : (edited[0] ?? keyOn(p.id));
          outcome.refusal = { key, message: e instanceof Error ? e.message : "The factory setting was not saved." };
          return false;
        }
      };
      const sendHost = async (): Promise<boolean> => {
        try {
          const answer = hostView(
            await saveProjectHost(p.id, { on: Boolean(values[keyVims(p.id)]), paused: Boolean(values[keyVPause(p.id)]), template: String(values[keyTemplate(p.id)]), gate_template: String(values[keyGate(p.id)]) }),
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
      const vimsOff = hostChanged && now[keyVims(p.id)] === true && values[keyVims(p.id)] === false;
      const steps = [factoryChanged && sendFactory, hostChanged && sendHost].filter((step): step is () => Promise<boolean> => step !== false);
      if (vimsOff) steps.reverse();
      for (const step of steps) if (!(await step())) break;
      return outcome;
    };
    const results = await Promise.all(changed.map(saveOne));
    const refusals: Refusal[] = [];
    const nextRefused: Record<string, ProjectRefusal> = {};
    const kept: Record<string, ProjectFactory> = {};
    const keptHost: Record<string, HostView> = {};
    let gone: Edits = {};
    results.forEach((result, i) => {
      const p = changed[i];
      if (result.refusal) {
        nextRefused[p.id] = result.refusal;
        refusals.push(result.refusal);
      }
      if (result.factory) {
        kept[p.id] = result.factory;
        gone = { ...gone, ...Object.fromEntries(factoryKeys(p.id).filter((key) => key in sent).map((key) => [key, sent[key]])) };
      }
      if (result.host) {
        keptHost[p.id] = result.host;
        gone = { ...gone, ...Object.fromEntries(hostKeys(p.id).filter((key) => key in sent).map((key) => [key, sent[key]])) };
      }
    });
    setAnsweredHost((a) => ({ ...a, ...Object.fromEntries(Object.entries(keptHost).map(([pid, value]) => [pid, { value, seq: state.settings.seq }])) }));
    const prior = answered;
    setAnswered((a) => ({ ...a, ...Object.fromEntries(Object.entries(kept).map(([pid, value]) => [pid, keepAnswer(prior[pid], value, context?.[pid] ?? FACTORY_OFF)])) }));
    setRefused((r) => ({ ...r, ...nextRefused }));
    setDraft((d) => {
      const nextEdits = { ...d.edits };
      const nextFrom = { ...d.from };
      for (const key of Object.keys(gone)) {
        if (nextEdits[key] === gone[key]) {
          delete nextEdits[key];
          delete nextFrom[key];
        } else {
          const owner = key.slice(0, key.lastIndexOf(":"));
          const landed = { ...(kept[owner] && flat(owner, kept[owner])), ...(keptHost[owner] && flatHost(owner, keptHost[owner])) };
          if (key in landed) nextFrom[key] = landed[key];
        }
      }
      return { edits: nextEdits, from: nextFrom };
    });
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
                <col className="w-26" />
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
                  <th scope="col" title={HELP.claims} className={headCell}>
                    Claims
                  </th>
                  <th scope="col" title={HELP.priority} className={headCell}>
                    Priority
                  </th>
                  <th scope="col" title={HELP.logins} className={headCell}>
                    GitHub logins
                  </th>
                  <th scope="col" title={HELP.arbiter} className={headCell}>
                    Arbiter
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
                const forced = hostKeys(p.id).some((key) => isChanged(key) || isStale(key)) || note?.vimsLogin === true || (note?.key !== undefined && hostKeys(p.id).includes(note.key));
                const isOpen = forced || open.has(p.id);
                const paused = Boolean(values[keyPaused(p.id)]);
                const on = Boolean(values[keyOn(p.id)]);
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
                        <RemoveRefusal project={p} removal={removal} />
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
                            <button
                              id={`${id}-${p.id}-on`}
                              type="button"
                              role="switch"
                              aria-checked={on}
                              aria-label={`Factory for ${p.name}`}
                              onClick={() => set(p.id, keyOn(p.id), !on)}
                              className={`${pill} ${on ? "border-emerald-400/50 bg-emerald-400/10 text-emerald-200" : "border-neutral-600 text-neutral-400"}`}
                            >
                              {on ? "On" : "Off"}
                            </button>,
                          )}
                          {cell(
                            keyPaused(p.id),
                            <button
                              id={`${id}-${p.id}-paused`}
                              type="button"
                              role="switch"
                              aria-checked={paused}
                              aria-label={`Pause claims for ${p.name}`}
                              onClick={() => set(p.id, keyPaused(p.id), !paused)}
                              className={`${pill} ${paused ? "border-amber-400/50 bg-amber-400/10 text-amber-200" : "border-neutral-600 text-neutral-300"}`}
                            >
                              {paused ? "Paused" : "Claiming"}
                            </button>,
                          )}
                          {cell(
                            keyPriority(p.id),
                            <select
                              id={`${id}-${p.id}-priority`}
                              aria-label={`Priority for ${p.name}`}
                              value={String(values[keyPriority(p.id)])}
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
                              placeholder="the coordinator's default"
                              value={String(values[keyLogins(p.id)])}
                              onChange={(e) => set(p.id, keyLogins(p.id), e.target.value)}
                              className="w-full rounded border border-transparent bg-transparent px-1.5 py-0.5 font-mono text-xs text-neutral-100 placeholder:text-neutral-600 hover:border-neutral-700 focus:border-neutral-400 focus:bg-neutral-950 focus:outline-none"
                            />,
                            saved.on && saved.logins.map((login) => <CoverageLine key={login} login={login} state={state} machines={machines} />),
                          )}
                          {cell(
                            keyArbiter(p.id),
                            <input
                              id={`${id}-${p.id}-arbiter`}
                              aria-label={`Arbiter login for ${p.name}`}
                              autoComplete="off"
                              spellCheck={false}
                              value={String(values[keyArbiter(p.id)])}
                              onChange={(e) => set(p.id, keyArbiter(p.id), e.target.value)}
                              className="w-full rounded border border-transparent bg-transparent px-1.5 py-0.5 font-mono text-xs text-neutral-100 placeholder:text-neutral-600 hover:border-neutral-700 focus:border-neutral-400 focus:bg-neutral-950 focus:outline-none"
                            />,
                          )}
                        </>
                      ) : (
                        <td colSpan={5} className="px-3 py-2.5 align-top text-xs text-neutral-500">
                          The factory setting shows once the daemon&apos;s settings arrive.
                        </td>
                      )}
                      <td className="px-2 py-2.5 text-right align-top">
                        <Popover.Root modal={false} onOpenChange={(opened) => opened && removal.setConfirming(null)}>
                          <Popover.Trigger aria-label={`More for ${p.name}`} className={button}>
                            …
                          </Popover.Trigger>
                          <Popover.Portal>
                            <Popover.Content aria-label={`More for ${p.name}`} side="left" align="start" sideOffset={4} collisionPadding={8} className="z-50 flex gap-1.5 rounded-md border border-neutral-700 bg-neutral-900 p-1.5 whitespace-nowrap shadow-lg">
                              <RemoveButtons project={p} removal={removal} />
                            </Popover.Content>
                          </Popover.Portal>
                        </Popover.Root>
                      </td>
                    </tr>
                    {isOpen && <ChildRows status={status} machines={machines} name={nameOf} />}
                    {isOpen && saved && savedHost && (
                      <tr className="bg-neutral-900/70">
                        <td colSpan={8} className="px-3 pb-3">
                          <div data-testid="vims-block" className="mt-1 border-t border-neutral-800 pt-3">
                            <h4 className="text-xs font-semibold tracking-wide text-neutral-400 uppercase">Vims</h4>
                                <Row label="Host" help="Where this project's runs build, read from the two switches: the fleet's, and Vims's.">
                                  <span data-testid="host" className="text-sm text-neutral-100">
                                    {projectHost(saved.on, savedHost.on)}
                                  </span>
                                  {saved.on && savedHost.on && (
                                    <p className="mt-1 text-xs text-amber-300">
                                      {state.factory?.[p.id]?.idle ? `Idle: ${state.factory[p.id].idle}` : "Both switches are on, so the project is idle until one is turned off. Turn one off."}
                                    </p>
                                  )}
                                </Row>
                                <Row label="Vims" help="Build this project's labelled issues on Vims. The fleet switch above must be off." htmlFor={`${id}-${p.id}-vims`} changed={isChanged(keyVims(p.id))} stale={isStale(keyVims(p.id))} note={<>{noteFor(keyVims(p.id))}{listRuns && <UnendedRuns runs={unended} />}</>}>
                                  <button
                                    id={`${id}-${p.id}-vims`}
                                    type="button"
                                    role="switch"
                                    aria-checked={Boolean(values[keyVims(p.id)])}
                                    aria-label={`Vims for ${p.name}`}
                                    onClick={() => set(p.id, keyVims(p.id), !values[keyVims(p.id)])}
                                    className={`${button} ${values[keyVims(p.id)] ? "border-emerald-400/50 text-emerald-200" : ""}`}
                                  >
                                    {values[keyVims(p.id)] ? "Vims on" : "Vims off"}
                                  </button>
                                </Row>
                                <Row label="Vims pause claims" help="Stop this project from claiming new issues on Vims. Runs already going carry on." htmlFor={`${id}-${p.id}-vpause`} changed={isChanged(keyVPause(p.id))} stale={isStale(keyVPause(p.id))} note={noteFor(keyVPause(p.id))}>
                                  <input
                                    id={`${id}-${p.id}-vpause`}
                                    type="checkbox"
                                    aria-label={`Vims pause claims for ${p.name}`}
                                    checked={Boolean(values[keyVPause(p.id)])}
                                    onChange={(e) => set(p.id, keyVPause(p.id), e.target.checked)}
                                  />
                                </Row>
                                <Row label="Vims template" help="The Vims template a run's workspace is made from. Turning Vims on needs one." htmlFor={`${id}-${p.id}-template`} changed={isChanged(keyTemplate(p.id))} stale={isStale(keyTemplate(p.id))} note={noteFor(keyTemplate(p.id))}>
                                  <input
                                    id={`${id}-${p.id}-template`}
                                    aria-label={`Vims template for ${p.name}`}
                                    autoComplete="off"
                                    spellCheck={false}
                                    value={String(values[keyTemplate(p.id)])}
                                    onChange={(e) => set(p.id, keyTemplate(p.id), e.target.value)}
                                    className={`${field} font-mono`}
                                  />
                                </Row>
                                <Row label="Vims gate template" help="The Vims template the gate runs in." htmlFor={`${id}-${p.id}-gate`} changed={isChanged(keyGate(p.id))} stale={isStale(keyGate(p.id))} note={noteFor(keyGate(p.id))}>
                                  <input
                                    id={`${id}-${p.id}-gate`}
                                    aria-label={`Vims gate template for ${p.name}`}
                                    autoComplete="off"
                                    spellCheck={false}
                                    value={String(values[keyGate(p.id)])}
                                    onChange={(e) => set(p.id, keyGate(p.id), e.target.value)}
                                    className={`${field} font-mono`}
                                  />
                                </Row>
                                <Row label="Vims login" help="The login Vims runs act as, written when Vims is turned on from the Vims integration's login. It is not edited here." note={note?.vimsLogin && <p className="mt-1 text-xs text-red-400">{note.message}</p>}>
                                  <span data-testid="vims-login" className="font-mono text-sm text-neutral-300">
                                    {savedHost.login}
                                  </span>
                                  {savedHost.login === "" && <span className="text-xs text-neutral-500">written when Vims is turned on</span>}
                                </Row>
                          </div>
                        </td>
                      </tr>
                    )}
                    {isOpen && onGithub(p.repo) && (
                      <tr className="bg-neutral-900/70">
                        <td colSpan={8} className="px-3 pb-3">
                          <FactoryConfigBlock project={p} />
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

const configPath = (project: string) => `/api/projects/${project}/factory-config`;

const problemLine = (problem: ConfigProblem) => (problem.field ? `${problem.field}: ${problem.message}` : problem.message);

const isProblem = (value: unknown): value is ConfigProblem => typeof value === "object" && value !== null && typeof (value as ConfigProblem).message === "string";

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
  return { text: json.text, head: json.head, branch: json.branch, errors: Array.isArray(json.errors) ? json.errors.filter(isProblem) : [] };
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

function FactoryConfigBlock({ project }: { project: Project }) {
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
    <div data-testid="factory-config-block" className="mt-1 border-t border-neutral-800 pt-3">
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
      {loaded.errors.length > 0 && (
        <div className="mt-2 text-xs text-amber-300">
          <p>This config does not load:</p>
          <ul className="mt-1 space-y-0.5 font-mono">
            {loaded.errors.map((problem, i) => (
              <li key={i}>{problemLine(problem)}</li>
            ))}
          </ul>
        </div>
      )}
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
        <td colSpan={7} className={`${treeCell} text-neutral-500`}>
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
            <td className={`${childCell} truncate font-mono`}>
              <RunPlace run={run} name={name} />
            </td>
            <td className={`${childCell} text-sky-300`}>{run.step}</td>
            <td className={childCell}>{run.minutes_used} min</td>
            <td colSpan={2} className={childCell}>{pr && number !== undefined && <PrLink url={pr} number={number} />}</td>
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
            <td className={treeCell}>{parts ? <Issue number={parts.issue} repo={parts} /> : <span>{item.run}</span>}</td>
            <td className={`${childCell} truncate font-mono`}>{item.machine ? heldPlace(item.machine, name) : "—"}</td>
            <td className={`${childCell} ${stuck ? "text-red-400" : "text-amber-300"}`}>{stuck ? "stuck" : "needs info"}</td>
            <td className={childCell} />
            <td colSpan={2} className={childCell}>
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
          placeholder="git@github.com:org/repo.git"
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
