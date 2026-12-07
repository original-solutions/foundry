import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Fragment, useId, useRef, useState, type FC, type FormEvent, type ReactNode, type Ref } from "react";
import { ApiError, type FactoryStatus, type HeldUp, type Priority, type Project, type ProjectFactory, type ProjectHost, type RunParts } from "./api";
import { useComposerDrafts } from "./composerDraft";
import { coverage } from "./coverage";
import { Issue, RunPlace } from "./FactoryRun";
import { FACTORY_OFF, factoryKey, keepAnswer, runParts, stillKept, useProjectFactory, type KeptAnswer } from "./factory";
import type { MachineView } from "./fleet";
import { button, dangerButton, field, primaryButton } from "./Modal";
import { integrationOf, vimsSettings, repoOwner } from "./integrations";
import { addProject, factoryRefusalField, hostRefusalField, newId, parseLogins, projectHost, saveProjectFactory, saveProjectHost, showLogins, useRemoval, type HostField, type Removal } from "./projectApi";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard } from "./ReviewBar";
import { Page, Row, type PageProps } from "./SettingsPage";

type Values = Record<string, boolean | string>;
type Edits = Partial<Values>;

const keyOn = (id: string) => `${id}:on`;
const keyLogins = (id: string) => `${id}:logins`;
const keyPaused = (id: string) => `${id}:paused`;
const keyPriority = (id: string) => `${id}:priority`;
const keyVims = (id: string) => `${id}:vims`;
const keyVPause = (id: string) => `${id}:vpause`;
const keyTemplate = (id: string) => `${id}:template`;
const keyGate = (id: string) => `${id}:gate`;

const hostRefusalKey: Record<Exclude<HostField, "login">, (id: string) => string> = { gate: keyGate, template: keyTemplate, fleet: keyOn, vims: keyVims, paused: keyVPause };

interface ProjectRefusal extends Refusal {
  vimsLogin?: true;
}

const factoryKeys = (id: string) => [keyOn(id), keyLogins(id), keyPaused(id), keyPriority(id)];
const hostKeys = (id: string) => [keyVims(id), keyVPause(id), keyTemplate(id), keyGate(id)];

interface HostView {
  on: boolean;
  paused: boolean;
  login: string;
  template: string;
  gate_template: string;
}
const hostView = (h: ProjectHost | undefined): HostView => ({ on: h?.on === true, paused: h?.paused === true, login: h?.login ?? "", template: h?.template ?? "", gate_template: h?.gate_template ?? "" });

const PRIORITIES: { value: Priority; label: string }[] = [
  { value: "high", label: "High" },
  { value: "normal", label: "Normal" },
  { value: "low", label: "Low" },
];

function flat(id: string, f: ProjectFactory): Values {
  return { [keyOn(id)]: f.on, [keyLogins(id)]: showLogins(f.logins), [keyPaused(id)]: f.paused, [keyPriority(id)]: f.priority ?? "normal" };
}

function flatHost(id: string, h: HostView): Values {
  return { [keyVims(id)]: h.on, [keyVPause(id)]: h.paused, [keyTemplate(id)]: h.template, [keyGate(id)]: h.gate_template };
}

function fieldsOf(projects: Project[], vimsIds: Set<string>): Field<Values>[] {
  const onOff = (v: boolean | string) => (v ? "on" : "off");
  return projects.flatMap((p) => [
    { key: keyOn(p.id), label: `${p.name} factory`, show: onOff },
    { key: keyLogins(p.id), label: `${p.name} logins`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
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

const withoutMachine = (message: string) => message.replace(/: [0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12} /i, ": ");

type Unended = { run: string; parts?: RunParts; step: string; place: ReactNode; pr?: string };

const DRAIN_GUIDANCE =
  "These runs end only while this project's Factory is on. In one save, tick this project's Pause claims and turn Factory on. On the Factory view, stop each building run, merge or close each open pull request, and close the issue of any run still in triage (reopen that issue only once Vims is on). Leave stuck and needs-info issues open; the next pass ends those runs. When the Factory view shows none of this project's runs, turn Factory off and Vims on in one save, leaving Pause claims ticked. If this list is still here after that save, a run is still open: turn Factory back on and repeat. Once Vims is on, untick Pause claims.";

const heldStep: Record<HeldUp["kind"], string> = { stuck: "stuck", needs_info: "needs-info" };

function unendedRuns(status: FactoryStatus | undefined, name: (id: string) => string): Unended[] {
  if (!status) return [];
  const live = status.runs.map((run): Unended => ({ run: run.run, parts: runParts(run), step: run.step, place: <RunPlace run={run} name={name} />, pr: run.pr_url }));
  const held = status.held_up.map(
    (item): Unended => ({
      run: item.run,
      parts: runParts(item),
      step: heldStep[item.kind] ?? item.kind,
      place: item.machine && <span>{integrationOf(item.machine)?.label ?? name(item.machine)}</span>,
      pr: item.pr_url ?? undefined,
    }),
  );
  return [...live, ...held].sort((a, b) => (a.parts?.issue ?? Infinity) - (b.parts?.issue ?? Infinity));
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
            {run.pr && (
              <a href={run.pr} target="_blank" rel="noreferrer" className="text-sky-300 hover:underline">
                pull request
              </a>
            )}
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
  return (
    <Page title="Projects">
      <p className="text-sm text-neutral-400">A project is a repo and a name, shared by every machine. A machine clones it the first time it hosts a workspace for it.</p>
      {projects.length === 0 && <p className="mt-4 text-neutral-500">No projects yet.</p>}
      <Blocks projects={projects} context={context} state={state} machines={machines} />
      <AddProjectForm onAdded={drafts.pickProject} className="mt-6" heading={<h3 className="text-sm font-medium text-neutral-200">Add a project</h3>} />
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
  const machineName = (machine: string) => machines.find((m) => m.id === machine)?.name ?? state.settings.machines.find((m) => m.id === machine)?.name ?? machine;
  const owners = vimsSettings(state.settings.host).owners.map((o) => o.toLowerCase());
  const vimsIds = new Set(projects.filter((p) => owners.includes(repoOwner(p.repo)?.toLowerCase() ?? "\0")).map((p) => p.id));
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
            { on: Boolean(values[keyOn(p.id)]), paused: Boolean(values[keyPaused(p.id)]), logins: parseLogins(String(values[keyLogins(p.id)])) },
            changes.some((c) => c.key === keyPriority(p.id)) ? (String(values[keyPriority(p.id)]) as Priority) : undefined,
            String(now[keyPriority(p.id)]) as Priority,
          );
          return true;
        } catch (e) {
          const field = factoryRefusalField(e instanceof ApiError ? e.field : undefined);
          const edited = factoryKeys(p.id).filter((key) => key in sent);
          const key = field ? { logins: keyLogins, on: keyOn, paused: keyPaused, priority: keyPriority }[field](p.id) : edited.includes(keyLogins(p.id)) ? keyLogins(p.id) : (edited[0] ?? keyOn(p.id));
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
          outcome.refusal = field === "login" ? { vimsLogin: true, message } : { key: field && hostRefusalKey[field](p.id), message };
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

  return (
    <>
      {projects.map((p) => {
        const saved = savedOf(p.id);
        const savedHost = hostOf(p.id);
        const note = refused[p.id];
        const unended = savedHost?.on !== true && (note?.key === keyVims(p.id) || saved?.on === false) ? unendedRuns(state.factory?.[p.id], machineName) : [];
        const listRuns = unended.length > 0;
        const isChanged = (key: string) => changes.some((c) => c.key === key);
        const isStale = (key: string) => stale.includes(key);
        const noteFor = (key: string) => {
          const refusal = note?.key === key ? note.message : undefined;
          if (!refusal && !isStale(key)) return undefined;
          return (
            <p className={`mt-1 text-xs ${refusal ? "text-red-400" : "text-amber-300"}`}>
              {refusal ?? `This changed elsewhere, to ${shown(key)}, since you edited it.`}
            </p>
          );
        };
        const shown = (key: string) => {
          const v = now[key];
          return fields.find((f) => f.key === key)?.show?.(v) ?? String(v);
        };
        return (
          <section key={p.id} id={`project-${p.id}`} aria-label={p.name} className="mt-5 rounded-lg border border-neutral-800 px-3 pt-3">
            <div className="flex items-center gap-3">
              <div className="min-w-0 flex-1">
                <p className="truncate font-medium text-neutral-100">{p.name}</p>
                <p className="truncate font-mono text-xs text-neutral-500" title={p.repo}>
                  {p.repo}
                </p>
              </div>
              <RemoveButtons project={p} removal={removal} />
            </div>
            <RemoveRefusal project={p} removal={removal} />
            {note && note.key === undefined && !note.vimsLogin && (
              <p role="alert" className="mt-1 text-xs text-red-400">
                {note.message}
              </p>
            )}
            {saved ? (
              <div className="mt-2">
                <Row label="Factory" help="Build this project's labelled issues." htmlFor={`${id}-${p.id}-on`} changed={isChanged(keyOn(p.id))} stale={isStale(keyOn(p.id))} note={noteFor(keyOn(p.id))}>
                  <button
                    id={`${id}-${p.id}-on`}
                    type="button"
                    role="switch"
                    aria-checked={Boolean(values[keyOn(p.id)])}
                    aria-label={`Factory for ${p.name}`}
                    onClick={() => set(p.id, keyOn(p.id), !values[keyOn(p.id)])}
                    className={`${button} ${values[keyOn(p.id)] ? "border-emerald-400/50 text-emerald-200" : ""}`}
                  >
                    {values[keyOn(p.id)] ? "Factory on" : "Factory off"}
                  </button>
                </Row>
                <Row
                  label="GitHub logins"
                  help="The factory claims issues as the first of these logins the coordinator holds a token for; the others stand in. Where the repo owner's GitHub App is installed on the repo, the factory's own GitHub calls go through the App. Separate logins with commas or spaces. Blank takes the coordinator's default."
                  htmlFor={`${id}-${p.id}-login`}
                  changed={isChanged(keyLogins(p.id))}
                  stale={isStale(keyLogins(p.id))}
                  note={
                    <>
                      {noteFor(keyLogins(p.id))}
                      {saved.on && saved.logins.map((login) => <CoverageLine key={login} login={login} state={state} machines={machines} />)}
                    </>
                  }
                >
                  <input
                    id={`${id}-${p.id}-login`}
                    aria-label={`GitHub logins for ${p.name}`}
                    autoComplete="off"
                    spellCheck={false}
                    placeholder="the coordinator's default"
                    value={String(values[keyLogins(p.id)])}
                    onChange={(e) => set(p.id, keyLogins(p.id), e.target.value)}
                    className={`${field} font-mono`}
                  />
                </Row>
                <Row label="Pause claims" help="Stop this project from claiming new issues. Runs already going carry on." htmlFor={`${id}-${p.id}-paused`} changed={isChanged(keyPaused(p.id))} stale={isStale(keyPaused(p.id))} note={noteFor(keyPaused(p.id))}>
                  <input
                    id={`${id}-${p.id}-paused`}
                    type="checkbox"
                    aria-label={`Pause claims for ${p.name}`}
                    checked={Boolean(values[keyPaused(p.id)])}
                    onChange={(e) => set(p.id, keyPaused(p.id), e.target.checked)}
                  />
                </Row>
                <Row
                  label="Priority"
                  help="A free machine goes to the project furthest below its share. High takes about twice Normal's share, and Low about half."
                  htmlFor={`${id}-${p.id}-priority`}
                  changed={isChanged(keyPriority(p.id))}
                  stale={isStale(keyPriority(p.id))}
                  note={noteFor(keyPriority(p.id))}
                >
                  <select id={`${id}-${p.id}-priority`} aria-label={`Priority for ${p.name}`} value={String(values[keyPriority(p.id)])} onChange={(e) => set(p.id, keyPriority(p.id), e.target.value)} className={field}>
                    {PRIORITIES.map((o) => (
                      <option key={o.value} value={o.value}>
                        {o.label}
                      </option>
                    ))}
                  </select>
                </Row>
                {savedHost && (
                  <div data-testid="vims-block" className="mt-3 border-t border-neutral-800 pt-3">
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
                )}
              </div>
            ) : (
              <p className="mt-2 pb-3 text-xs text-neutral-500">The factory setting shows once the daemon&apos;s settings arrive.</p>
            )}
          </section>
        );
      })}
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={look} />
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
