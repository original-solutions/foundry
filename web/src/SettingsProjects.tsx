import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Fragment, useId, useRef, useState, type FC, type FormEvent, type ReactNode, type Ref } from "react";
import { ApiError, type Priority, type Project, type ProjectFactory, type ProjectHost } from "./api";
import { useComposerDrafts } from "./composerDraft";
import { coverage } from "./coverage";
import { FACTORY_OFF, factoryKey, keepAnswer, stillKept, useProjectFactory, type KeptAnswer } from "./factory";
import type { MachineView } from "./fleet";
import { button, dangerButton, field, primaryButton } from "./Modal";
import { vimsSettings, repoOwner } from "./integrations";
import { addProject, factoryRefusalField, hostRefusalField, newId, parseLogins, projectHost, saveProjectFactory, saveProjectHost, showLogins, useRemoval, type HostField, type Removal } from "./projectApi";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard } from "./ReviewBar";
import { Page, Row, type PageProps } from "./SettingsPage";

/**
 * What each project's rows hold, as `{id}:on`, `{id}:logins` (the logins as one text field), `{id}:paused` and `{id}:priority`,
 * and for a project that may run on Vims `{id}:vims`, `{id}:vpause`, `{id}:template` and `{id}:gate`, so edits and changes are keyed alike.
 */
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

/** The value whose row shows a refusal naming each Vims field; the Vims login has a row but no value. */
const hostRefusalKey: Record<Exclude<HostField, "login">, (id: string) => string> = { gate: keyGate, template: keyTemplate, fleet: keyOn, vims: keyVims, paused: keyVPause };

/** A project's refused save, shown beside the row of the value `key` names, in the Vims login row when `vimsLogin`, or else at the top of its block. */
interface ProjectRefusal extends Refusal {
  vimsLogin?: true;
}

const factoryKeys = (id: string) => [keyOn(id), keyLogins(id), keyPaused(id), keyPriority(id)];
const hostKeys = (id: string) => [keyVims(id), keyVPause(id), keyTemplate(id), keyGate(id)];

/** A project's Vims setting with its absent fields read as off, not paused and blank. */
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

/** One project's setting as the flat values the bar compares; the logins are compared as the list they parse to, so spacing and separators do not count. */
function flat(id: string, f: ProjectFactory): Values {
  return { [keyOn(id)]: f.on, [keyLogins(id)]: showLogins(f.logins), [keyPaused(id)]: f.paused, [keyPriority(id)]: f.priority ?? "normal" };
}

/** One project's Vims setting as the flat values the bar compares. */
function flatHost(id: string, h: HostView): Values {
  return { [keyVims(id)]: h.on, [keyVPause(id)]: h.paused, [keyTemplate(id)]: h.template, [keyGate(id)]: h.gate_template };
}

/** The fields the bar lists for `projects`: each project's switch, logins, pause and priority, and for those in `vimsIds` its Vims switch, pause and templates. */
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

/** The part of a coverage line that names machines: each a link to its page. */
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

/** Which machines hold `login`, as a line under it; amber when no online machine does. */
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

/**
 * Settings → Projects: a block per project (`id="project-{id}"`, which the Factory view links
 * to) with its repo as the settings show it and its factory switch, GitHub logins (an ordered list), pause and priority, then
 * the form that adds a project. The controls collect in the review bar, each as old → new,
 * and one Save sends one request per changed project, the whole setting built from the newest
 * value the settings hold for it plus its edits; a refused project stays, with the reason beside
 * its field. Before the daemon's settings arrive the setting is unknown and no control is shown,
 * since a change built from a guess would overwrite it. Under the logins of a project whose factory
 * is on, a line for each says which machines hold it (the saved logins, until a changed list is saved).
 * Remove, which asks once more, and Add send at once, outside the bar: Add keeps what was typed
 * on a refusal and sends again under the same id until the typing changes, and a project added is
 * picked in the task box.
 */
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
  /**
   * What was typed, by `{id}:field` (only the fields touched; the rest are the settings'), and what
   * the settings held for each edited field when it was last edited or looked at, to tell that it
   * moved since.
   */
  const [draft, setDraft] = useState<{ edits: Edits; from: Edits }>({ edits: {}, from: {} });
  const { edits, from } = draft;
  /** The reason a project's save was refused, by project id, and where it is shown. */
  const [refused, setRefused] = useState<Record<string, ProjectRefusal>>({});
  /**
   * What the daemon answered to a project's last accepted save, by project id, kept by the rule the
   * Projects dialog keeps its answers by, so the page does not fall back to an older value while
   * the new one is on its way over the events socket.
   */
  const [answered, setAnswered] = useState<Record<string, KeptAnswer>>({});
  /** The Vims setting the coordinator answered to a project's last accepted save, and the settings' seq it was answered under: it holds until the settings change. */
  const [answeredHost, setAnsweredHost] = useState<Record<string, { value: HostView; seq: number }>>({});
  const removal = useRemoval();
  const owners = vimsSettings(state.settings.host).owners.map((o) => o.toLowerCase());
  /** The projects whose repo owner is in `host:vims.owners`, in any case. */
  const vimsIds = new Set(projects.filter((p) => owners.includes(repoOwner(p.repo)?.toLowerCase() ?? "\0")).map((p) => p.id));
  const hostOf = (projectId: string): HostView | undefined => {
    if (!vimsIds.has(projectId)) return undefined;
    const kept = answeredHost[projectId];
    return kept && kept.seq === state.settings.seq ? kept.value : hostView(state.settings.project_host?.[projectId]);
  };

  if (context && Object.entries(answered).some(([pid, a]) => !stillKept(a, context[pid] ?? FACTORY_OFF))) {
    setAnswered((a) => Object.fromEntries(Object.entries(a).filter(([pid, kept]) => stillKept(kept, context[pid] ?? FACTORY_OFF))));
  }

  /** A project's saved factory setting: the settings', or the answer to a save they have not caught up with. */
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
  // A logins field is compared as its parsed list, so spacing and separators do not count as an edit.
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

  /** Takes what the settings hold now as seen for every stale field, so each is marked again only if it moves again. */
  const look = () => setDraft((d) => ({ ...d, from: { ...d.from, ...Object.fromEntries(stale.map((key) => [key, now[key]])) } }));

  const save = async (): Promise<Refusal[]> => {
    const changed = projects.filter((p) => changes.some((c) => c.key.startsWith(`${p.id}:`)));
    const sent = { ...edits };
    type Outcome = { factory?: ProjectFactory; host?: HostView; refusal?: ProjectRefusal };
    /** One project's saves: its factory setting and its Vims setting, each only when something of it changed. A refusal stops the project's next save. */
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
            // Only a priority that differs from the saved one is sent; otherwise the stored one stays.
            changes.some((c) => c.key === keyPriority(p.id)) ? (String(values[keyPriority(p.id)]) as Priority) : undefined,
            String(now[keyPriority(p.id)]) as Priority,
          );
          return true;
        } catch (e) {
          // Placed by the key of the field the daemon names; a refusal that names none (an older coordinator, a 503) keeps the logins when they were edited, else the first field edited.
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
          // The login is the coordinator's, written at turn-on; an answer that leaves it out leaves it as it was.
          outcome.host = { ...answer, login: answer.login || (hostOf(p.id)?.login ?? "") };
          return true;
        } catch (e) {
          const message = e instanceof Error ? e.message : "The Vims setting was not saved.";
          // Placed by the key of the field the daemon names; one that names none is shown at the top of the project's block.
          const field = hostRefusalField(e instanceof ApiError ? e.field : undefined);
          outcome.refusal = field === "login" ? { vimsLogin: true, message } : { key: field && hostRefusalKey[field](p.id), message };
          return false;
        }
      };
      // Turning Vims off goes first, so the fleet switch can be turned on after it; every other order is the fleet's first, so Vims can be turned on after it is turned off.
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
    // Each answer is kept after the one kept when the save was sent, from the settings it was sent from.
    const prior = answered;
    setAnswered((a) => ({ ...a, ...Object.fromEntries(Object.entries(kept).map(([pid, value]) => [pid, keepAnswer(prior[pid], value, context?.[pid] ?? FACTORY_OFF)])) }));
    setRefused((r) => ({ ...r, ...nextRefused }));
    // A saved field leaves unless typing since the send changed it: that stays, measured from what was saved.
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
                    <Row label="Vims" help="Build this project's labelled issues on Vims. The fleet switch above must be off." htmlFor={`${id}-${p.id}-vims`} changed={isChanged(keyVims(p.id))} stale={isStale(keyVims(p.id))} note={noteFor(keyVims(p.id))}>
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
              // Before the settings arrive the factory setting is unknown: a change built from a guess would overwrite it.
              <p className="mt-2 pb-3 text-xs text-neutral-500">The factory setting shows once the daemon&apos;s settings arrive.</p>
            )}
          </section>
        );
      })}
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={look} />
    </>
  );
}

/** A project's Remove, which asks once more before it sends; one project of the list asks at a time. */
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

/** Why the daemon refused to remove `project`, when it did. */
export function RemoveRefusal({ project, removal }: { project: Project; removal: Removal }) {
  const { remove } = removal;
  if (!remove.isError || remove.variables !== project.id) return null;
  return (
    <p role="alert" className="mt-1 text-xs text-red-400">
      {remove.error.message}
    </p>
  );
}

/**
 * The form that adds a project. A refused add keeps what was typed and says why under the form;
 * an add sent again with nothing retyped goes under the same id, so an add whose answer came too
 * late is not made twice. `onAdded` is given the new project's id. `heading` goes above the
 * fields, and `children` (a dialog's Close) before Add.
 */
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
  /** Name's field, for a dialog that starts the keyboard there. */
  nameRef?: Ref<HTMLInputElement>;
  children?: ReactNode;
}) {
  const [name, setName] = useState("");
  const [repo, setRepo] = useState("");
  /** The id the typed project is added under, until it is added or the typing changes. */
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
