import { useMutation, useMutationState, useQuery, type MutationState } from "@tanstack/react-query";
import { Link, useLocation, useNavigate } from "@tanstack/react-router";
import { Popover } from "radix-ui";
import { Fragment, useEffect, useId, useRef, useState, type FC, type FormEvent, type ReactNode, type Ref } from "react";
import { factoryOverview, get, post, refused as refusedBy, type FactoryStatus, type UnendedRun, type Project, type ProjectFactory, type RunParts } from "./api";
import { useComposerDrafts } from "./composerDraft";
import { coverage } from "./coverage";
import { PrLink } from "./FactoryMark";
import { Issue, RunPlace, RunWorkspace, WorkspaceLink } from "./FactoryRun";
import { factoryKey, prNumber, runParts, useProjectFactory } from "./factory";
import type { MachineView } from "./fleet";
import { DIRECTOR_MODEL, FACTORY_DEFAULTS } from "./generated/limits";
import type { ConfigLimit, ConfigProblem, ConfigProposed, FactoryConfig, MergeQueueGate } from "./generated/rest";
import type { FactorySettings, MergeQueue } from "./generated/wire";
import { readFactory, type Shown } from "./factoryReadout";
import { ModelPicker } from "./ModelPicker";
import { ChevronIcon, InfoIcon } from "./accountIcons";
import { MoreIcon } from "./icons";
import { button, dangerButton, field, inlineField, largeButton, Modal, primaryButton } from "./Modal";
import { integrationOf, onGithub } from "./integrations";
import { projectSpot, readProject } from "./landing";
import { ProjectFace } from "./ProjectFace";
import { localTimes } from "./localTimes";
import { addProject, newId, useRemoval, useRenaming, type Removal, type Renaming } from "./projectApi";
import { type AllowedChoice, allowedChoices, allowedLine, COLUMNS, fleetKeyOf, followed, followValue, type HostView, joinIds, keyDirector, keyGate, keyMachines, keyMergeQueue, keyReleaseManager, keyTemplate, keyVims, MERGE_QUEUES, NOT_SET, PRIORITIES, reviewLines, type Setting, SETTING_HELP, SETTING_LABEL, settingKey, SETTINGS, settingText, splitIds } from "./projectFields";
import { keyFollows, keyOn } from "./projectSavePlan";
import { ReviewBar } from "./ReviewBar";
import { LockedReason, UseDefault } from "./SettingsFactory";
import { TodoLine } from "./SettingsFactoryStatus";
import { SettingEffort, SettingInput, SettingPick, SettingSelect } from "./SettingSelect";
import { changeMark, Page, pageAction, Row, type PageProps } from "./SettingsRow";
import { BranchIcon } from "./SplitTasks";
import { rightNow } from "./slots";
import { Switch } from "./Switch";
import { useProjectsDraft, type ProjectsDraft, type ProjectsDraftProps } from "./useProjectsDraft";

const ON_OPTIONS = [
  { value: "true", label: "Enabled" },
  { value: "false", label: "Disabled" },
];

const withValue = (offered: readonly string[], value: string) => [...offered, ...(value && !offered.includes(value) ? [value] : [])].map((v) => ({ value: v, label: v }));

const loginChoices = (held: readonly string[], value: string) => (value === "" ? [{ value: "", label: "None" }, ...withValue(held, value)] : withValue(held, value));

function heldLogins(held: PageProps["state"]["held"], machines: MachineView[]): string[] {
  const listed = new Set(machines.map((m) => m.id));
  return [...new Set(Object.entries(held).flatMap(([id, h]) => (listed.has(id) ? h.logins : [])))].sort();
}

const HELP = {
  director:
    "Only for rulings on review-gate findings: the GitHub login the Director posts them under. Answers and retries need no login. It needs write access to the repo. It must not be one of the project's GitHub logins or an instructor.",
  machines: "Only these machines build this project and run its gate. When none of them can take an issue, it waits, and it does not overflow to Vims. A run already going keeps its machine.",
};
const rail = "relative before:pointer-events-none before:absolute before:inset-y-0 before:left-1/2 before:w-px before:bg-(--set-accent-text)/40";
const rowButton = `${largeButton} w-40 @max-xl:w-auto`;

function ResetIcon() {
  return (
    <svg aria-hidden width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" className="shrink-0 text-(--set-muted)">
      <path d="M3 8a5 5 0 1 0 1.5-3.6M3 2.5v2.5h2.5" />
    </svg>
  );
}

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

function Mark({ shown, plain = false }: { shown: string; plain?: boolean }) {
  if (shown === "")
    return <span aria-hidden className="relative z-10 inline-block size-4 rounded-full border-2 border-(--set-accent-text) bg-(--set-card)" />;
  return (
    <span className={`relative z-10 inline-flex items-center gap-1.5 rounded-md border bg-(--set-card) px-2.5 py-1.5 text-[13px] ${plain ? "border-(--set-border) text-(--set-text)" : "border-(--set-accent-text)/50 font-semibold text-(--set-accent-text)"}`}>
      {!plain && branchIcon}
      <span className="min-w-0 break-words">{shown}</span>
    </span>
  );
}

function statusWords(status: FactoryStatus | undefined): { line: string; busy: boolean } {
  if (!status) return { line: "no status yet", busy: false };
  const { building, gates, waiting, blocked } = rightNow([status]);
  const counted: [number, string][] = [
    [building, "building"],
    [gates, "in the gate"],
    [waiting, "ready"],
    [blocked, "blocked"],
  ];
  const parts = counted.filter(([count]) => count > 0).map(([count, what]) => `${count} ${what}`);
  if (parts.length > 0) return { line: parts.join(" · "), busy: building + gates > 0 };
  return { line: status.idle ? "idle" : "nothing ready", busy: false };
}

function StatusLine({ id, shown, status, on, unread }: { id: string; shown: Shown | undefined; status: FactoryStatus | undefined; on: boolean | undefined; unread: string | undefined }) {
  if (on === undefined) return null;
  const problem = shown?.facts.problems.find((pr) => pr.todo.act && pr.line);
  const { line, busy } = unread ? { line: unread, busy: false } : statusWords(status);
  const [dot, words, tone] = problem ? ["bg-(--set-err)", problem.line ?? "", "text-(--set-err)"] : !on ? ["bg-(--set-dim)", "factory off", "text-(--set-muted)"] : [busy ? "bg-(--set-accent-text)" : "bg-(--set-dim)", line, "text-(--set-muted)"];
  return (
    <p id={id} className={`mt-1 flex min-w-0 items-baseline gap-2 pl-0.5 text-[13px] ${tone}`}>
      <span aria-hidden className={`size-1.5 shrink-0 -translate-y-px rounded-full ${dot}`} />
      <span className="truncate" title={words}>
        {words}
      </span>
    </p>
  );
}

const PRIORITY_LINE = "Priority: a free machine goes to the project furthest below its share. High takes about twice Normal's share, and Low about half.";

const childRow = "text-xs text-(--set-text) @max-3xl:flex @max-3xl:flex-wrap @max-3xl:gap-x-3 @max-3xl:px-4 @max-3xl:py-2.5";
const childCell = "px-3 py-1.5 align-top @max-3xl:p-0 @max-3xl:empty:hidden";
const treeCell = "border-l border-(--set-border) py-1.5 pr-3 pl-4 align-top @max-3xl:w-full @max-3xl:border-l-0 @max-3xl:p-0 @max-3xl:pb-1";

function Machines({ ids, machines }: { ids: string[]; machines: MachineView[] }) {
  return ids.map((id, i) => (
    <Fragment key={id}>
      {i > 0 && ", "}
      <Link to="/settings/machines/$machine" params={{ machine: id }} className="text-(--set-accent-text) hover:underline">
        {machines.find((m) => m.id === id)?.name ?? id}
      </Link>
    </Fragment>
  ));
}

const heldPlace = (machine: string, name: (id: string) => string) => integrationOf(machine)?.label ?? name(machine);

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
      <ul aria-label="Runs that have not ended" className="mt-2 space-y-1.5 text-xs text-(--set-text)">
        {runs.map((run) => (
          <li key={run.run} className="flex flex-wrap items-center gap-x-2 gap-y-1">
            {run.parts ? <Issue number={run.parts.issue} repo={run.parts} /> : <span>{run.run}</span>}
            <span className="text-(--set-accent-text)">{run.step}</span>
            {run.place}
            {run.pr && run.number !== undefined && <PrLink url={run.pr} number={run.number} />}
          </li>
        ))}
      </ul>
      <p className="mt-2 text-xs text-(--set-muted)">{DRAIN_GUIDANCE}</p>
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
      <p data-testid="coverage" title={login.trim()} className={`mt-1 text-xs ${found.none ? "text-(--set-warn)" : "text-(--set-muted)"}`}>
        held on {machines.length}/{machines.length} machines
      </p>
    );
  }
  if (found.none) {
    return (
      <p data-testid="coverage" className="mt-1 text-xs text-(--set-warn)">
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
    <p data-testid="coverage" className={`mt-1 text-xs ${acting ? "text-(--set-warn)" : "text-(--set-muted)"}`}>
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
      {projects.length === 0 && <p className="text-(--set-dim)">No projects yet.</p>}
      <Blocks projects={projects} context={context} state={state} machines={machines} here={here} />
    </Page>
  );
};

function Blocks(props: ProjectsDraftProps) {
  const { projects, context, state, machines } = props;
  const draft = useProjectsDraft(props);
  const { fleetRefusal, nameOf, seeded, changes, stale, discard, save, look, defaults, lockOf, followers, overridden } = draft;
  const removal = useRemoval();
  const renaming = useRenaming();
  const navigate = useNavigate();
  const selected = readProject(useLocation({ select: (l) => l.hash }))?.mark;
  const setSelected = (projectId: string | undefined) => void navigate({ to: ".", search: (s) => s, hash: projectId === undefined ? "" : projectSpot(projectId) });
  const heading = useRef<HTMLHeadingElement>(null);
  const last = useRef(selected);
  const { data: overview, isError: unreadable } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, retry: false });
  const unread = overview ? undefined : unreadable ? "status could not be read" : "reading status…";
  const reading = readFactory(overview, state.factory, state.settings, nameOf);
  const shownBy = (p: Project) => reading.shown.find((r) => r.entry.id === p.id);
  const logins = heldLogins(state.held, machines);
  const selectedProject = projects.find((p) => projectSpot(p.id) === selected);
  useEffect(() => {
    const was = last.current;
    if (was === selected) return;
    last.current = selected;
    if (document.activeElement && document.activeElement !== document.body) return;
    if (selectedProject) heading.current?.focus();
    else document.querySelector<HTMLElement>(`[data-opens="${CSS.escape(was ?? "")}"]`)?.focus();
  }, [selected, selectedProject]);

  const rowOf = (p: Project, chosen?: boolean) => <ProjectRow key={p.id} project={p} chosen={chosen === true} compact={chosen !== undefined} onPick={() => setSelected(p.id)} shown={shownBy(p)} status={state.factory?.[p.id]} unread={unread} draft={draft} />;

  return (
    <>
      {projects.length > 0 && !selectedProject && (
        <>
          <div className="flex flex-wrap items-center gap-x-6 gap-y-3">
            <h3 className="text-[20px] font-semibold text-(--set-text)">{`${projects.length} ${projects.length === 1 ? "project" : "projects"}`}</h3>
            {context && <span className="text-sm text-(--set-muted)">{`${projects.length - overridden} ${projects.length - overridden === 1 ? "uses" : "use"} every default · ${overridden} ${overridden === 1 ? "has overrides" : "have overrides"}`}</span>}
            <span className="ml-auto flex items-center gap-3 max-sm:ml-0 max-sm:w-full">
              <span className="text-sm text-(--set-muted)">Default GitHub login</span>
              <span className="w-64 min-w-0 max-sm:flex-1"><DefaultControl setting="login" label="Default GitHub login" draft={draft} logins={logins} /></span>
            </span>
          </div>
          <div className="text-right max-sm:text-left">{seeded && logins.length === 0 && <LoginHint logins={logins} current={defaults.login} />}</div>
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
                  <DefaultControl setting={setting} label={`${SETTING_LABEL[setting]} for all projects`} draft={draft} logins={logins} />
                </div>
              ))}
              <span className="hidden w-16 shrink-0 @4xl:block" />
            </div>
            <div className="divide-y divide-(--set-border)">{projects.map((p) => rowOf(p))}</div>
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
                <div className="divide-y divide-(--set-border)">{projects.map((p) => rowOf(p, p.id === selectedProject.id))}</div>
              </div>
              <ProjectPage project={selectedProject} heading={heading} shown={shownBy(selectedProject)} draft={draft} state={state} machines={machines} logins={logins} removal={removal} renaming={renaming} />
            </div>
          </div>
        </>
      )}
      <ReviewBar changes={reviewLines(changes, projects, followers)} onSave={save} onDiscard={discard} stale={stale} onLook={look} />
    </>
  );
}

function ProjectRow({ project: p, chosen, compact, onPick, shown, status, unread, draft }: { project: Project; chosen: boolean; compact: boolean; onPick: () => void; shown: Shown | undefined; status: FactoryStatus | undefined; unread: string | undefined; draft: ProjectsDraft }) {
  const id = useId();
  const { savedOf, now, hasDefault, shownOf } = draft;
  const saved = savedOf(p.id);
  const own = saved ? COLUMNS.filter((setting) => shownOf(p.id, setting) !== "") : [];
  const described = `${id}-about`;
  return (
    <button
      type="button"
      aria-current={chosen || undefined}
      aria-label={`Edit ${p.name}`}
      aria-describedby={`${described}-status ${described}-settings`}
      data-opens={projectSpot(p.id)}
      onClick={onPick}
      className={`group flex w-full items-center gap-3 border-l-2 px-5 py-3.5 text-left ${chosen ? "border-l-(--set-accent-text) bg-(--set-accent-wash)" : "border-l-transparent hover:bg-(--set-raised)/50"}`}
    >
      <span className="min-w-0 flex-1">
        <span className="flex min-w-0 items-center gap-2.5">
          <ProjectFace project={p.name} className="size-5 text-[9px]" />
          <span className="truncate font-semibold text-(--set-text)" title={p.repo}>
            {p.name}
          </span>
        </span>
        <StatusLine id={`${described}-status`} shown={shown} status={status} on={saved ? now[keyOn(p.id)] === true : undefined} unread={unread} />
        {saved && (
          <span id={`${described}-settings`} className="sr-only">
            {SETTINGS.map((setting) => `${SETTING_LABEL[setting]}: ${shownOf(p.id, setting) || "uses default"}`).join(", ")}
          </span>
        )}
        {!compact && own.length > 0 && (
          <span className="mt-2.5 flex flex-wrap gap-2 @4xl:hidden">
            {own.map((setting) => (
              <Mark key={setting} plain={!hasDefault(setting)} shown={`${SETTING_LABEL[setting]}: ${shownOf(p.id, setting)}`} />
            ))}
          </span>
        )}
      </span>
      {!compact && saved && (
        <>
          {COLUMNS.map((setting) => (
            <span key={setting} className={`${rail} -my-3.5 hidden w-36 shrink-0 place-items-center self-stretch py-3.5 @4xl:grid`}>
              <Mark plain={!hasDefault(setting)} shown={shownOf(p.id, setting)} />
            </span>
          ))}
        </>
      )}
      <span className={`flex w-4 shrink-0 items-center justify-end gap-1.5 @4xl:w-16 text-[13px] font-medium ${chosen ? "text-(--set-accent-text)" : "text-(--set-muted) group-hover:text-(--set-accent-text)"}`}>
        {!compact && <span className="hidden @4xl:group-hover:inline">Edit</span>}
        <ChevronIcon className={chosen ? "rotate-[-90deg]" : "-rotate-90"} />
      </span>
    </button>
  );
}

function ChangedNote({ line }: { line: string | undefined }) {
  return line ? <p className="mt-1 text-xs text-(--set-warn)">{line}</p> : null;
}

function ProjectNote({ projectId, keys, draft }: { projectId: string; keys: string[]; draft: ProjectsDraft }) {
  const { refused, isStale, changedLine } = draft;
  const note = refused[projectId];
  const refusal = note?.key !== undefined && keys.includes(note.key) ? note.message : undefined;
  return refusal ? <p className="mt-1 text-xs text-(--set-err)">{refusal}</p> : <ChangedNote line={changedLine(keys.find(isStale) ?? keys[0])} />;
}

function LoginHint({ logins, current }: { logins: string[]; current: string }) {
  if (logins.some((login) => login !== current)) return null;
  return (
    <p className="mt-1.5 text-xs text-(--set-dim)">
      To offer another login here, run <code className="rounded bg-(--set-raised) px-1 py-px font-mono text-(--set-text) select-all">foundryd secret set github:&lt;login&gt;</code> on the coordinator.
    </p>
  );
}

function DefaultControl({ draft, logins, ...picker }: { setting: Setting; label: string; draft: ProjectsDraft; logins: string[] }) {
  const { changedLine, markOf } = draft;
  const key = fleetKeyOf[picker.setting];
  const mark = markOf(key);
  return (
    <>
      <span {...mark.attributes} className={`relative block ${mark.className}`}>
        <DefaultPicker {...picker} draft={draft} logins={logins} />
      </span>
      <ChangedNote line={changedLine(key)} />
    </>
  );
}

function DefaultPicker({ setting, label, draft, logins }: { setting: Setting; label: string; draft: ProjectsDraft; logins: string[] }) {
  const { seeded, defaults, lockOf, setDefault } = draft;
  const locked = !!lockOf(setting, true);
  if (setting === "model")
    return (
      <ModelPicker
        model={defaults.model}
        onModel={(model) => setDefault("model", model)}
        disabled={locked}
        trigger={() => (
          <SettingPick aria-label={label} title={defaults.model} disabled={locked}>
            {defaults.model}
          </SettingPick>
        )}
      />
    );
  if (setting === "effort") return <SettingEffort aria-label={label} value={defaults.effort} disabled={locked} onChange={(next) => setDefault("effort", next)} />;
  if (!seeded) return <SettingSelect aria-label={label} value="" disabled options={[{ value: "", label: NOT_SET }]} />;
  const options = setting === "on" ? ON_OPTIONS : setting === "priority" ? PRIORITIES : loginChoices(logins, defaults.login);
  return <SettingSelect aria-label={label} value={String(defaults[setting])} disabled={locked} onChange={(e) => setDefault(setting, e.target.value)} options={options} />;
}

function OverrideControl({ project: p, setting, draft, logins }: { project: Project; setting: Setting; draft: ProjectsDraft; logins: string[] }) {
  const { seeded, values, set, defaults, valueOf, lockOf } = draft;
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
          <SettingPick tone="override" aria-label={label} title={v || defaults.model} disabled={!!lockOf(setting, false)}>
            {v || defaults.model}
          </SettingPick>
        )}
      />
    );
  if (setting === "effort") return <SettingEffort tone="override" aria-label={label} value={v} disabled={!!lockOf(setting, false)} onChange={(next) => set(p.id, key, next)} />;
  const options = setting === "on" ? ON_OPTIONS : setting === "priority" ? PRIORITIES : loginChoices(logins, v);
  return <SettingSelect tone={seeded ? "override" : "plain"} aria-label={label} value={setting === "on" ? String(values[key] === true) : v} disabled={!!lockOf(setting, false)} onChange={(e) => set(p.id, key, setting === "on" ? e.target.value === "true" : e.target.value)} options={options} />;
}

function ProjectMenu({ project: p, removal, renaming }: { project: Project; removal: Removal; renaming: Renaming }) {
  return (
    <Popover.Root
      modal={false}
      onOpenChange={(opened) => {
        if (!opened) return;
        removal.setConfirming(null);
        renaming.setRenaming(null);
      }}
    >
      <Popover.Trigger aria-label={`More for ${p.name}`} className="grid size-9 place-items-center rounded-lg text-(--set-muted) hover:bg-(--set-raised) hover:text-(--set-text)">
        <MoreIcon />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content aria-label={`More for ${p.name}`} side="left" align="start" sideOffset={4} collisionPadding={8} className="z-50 flex flex-col items-end gap-1.5 rounded-md border border-(--set-border) bg-(--set-card) p-1.5 whitespace-nowrap shadow-lg">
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
}

function SettingRow({ project: p, saved, setting, draft, state, machines, logins }: { project: Project; saved: ProjectFactory; setting: Setting; draft: ProjectsDraft; state: PageProps["state"]; machines: MachineView[]; logins: string[] }) {
  const { values, defaults, valueOf, hasDefault, lockOf, followLock, isChanged, isStale, followsIn, override, toDefault } = draft;
  const keys = [settingKey[setting](p.id), ...(followed(setting) ? [keyFollows(p.id, setting)] : [])];
  const inherited = followsIn(p.id, setting, values);
  const overridden = !inherited && hasDefault(setting);
  const byDefault = hasDefault(setting) ? settingText(setting, followValue(setting, defaults), defaults) : NOT_SET;
  const mark = changeMark({ changed: keys.some(isChanged), stale: keys.some(isStale) });
  return (
    <tr {...mark.attributes} className={`border-b border-(--set-border) last:border-b-0 @max-xl:grid @max-xl:grid-cols-[minmax(0,1fr)_auto] @max-xl:items-center @max-xl:gap-x-3 @max-xl:gap-y-2.5 @max-xl:px-4 @max-xl:py-4 ${overridden ? "bg-(--set-accent-wash)" : ""} ${mark.className}`}>
      <td className="px-6 py-4 align-middle @max-xl:col-span-2 @max-xl:p-0">
        <p className="text-[15px] font-semibold text-(--set-text)">{SETTING_LABEL[setting]}</p>
        <p className="mt-1 text-[13px] text-(--set-muted)">{SETTING_HELP[setting]}</p>
        {setting === "login" && saved.on && saved.logins.map((login) => <CoverageLine key={login} login={login} state={state} machines={machines} />)}
        {setting === "login" && !inherited && <LoginHint logins={logins} current={valueOf(p.id, setting)} />}
        <ProjectNote projectId={p.id} keys={keys} draft={draft} />
      </td>
      <td className="px-2 py-4 align-middle @max-xl:p-0">
        <span className="flex items-center gap-3">
          <span className="hidden text-[13px] whitespace-nowrap text-(--set-muted) @max-xl:inline">Default</span>
          <span title={byDefault} className={`min-w-0 truncate text-[15px] ${inherited ? "text-(--set-text)" : "text-(--set-muted)"}`}>{byDefault}</span>
          <span aria-hidden className="flex flex-1 items-center gap-1 text-(--set-dim) @max-xl:hidden">
            {inherited ? <Mark shown="" /> : overridden && branchIcon}
            <span className={`h-px flex-1 ${overridden ? "bg-(--set-accent-text)" : "bg-(--set-border)"}`} />›
          </span>
        </span>
      </td>
      <td className={`px-2 py-4 align-middle @max-xl:order-last @max-xl:col-span-2 @max-xl:p-0 ${inherited ? "@max-xl:hidden" : ""}`}>{inherited ? <span className="text-[15px] text-(--set-muted)">Inherited</span> : <OverrideControl project={p} setting={setting} draft={draft} logins={logins} />}</td>
      <td className="py-4 pr-6 pl-2 text-right align-middle @max-xl:p-0">
        {inherited ? (
          <button type="button" disabled={!!lockOf(setting, false)} aria-label={`Override ${SETTING_LABEL[setting]}`} onClick={() => override(p, setting)} className={rowButton}>
            Override
            {branchIcon}
          </button>
        ) : (
          <UseDefault label={SETTING_LABEL[setting]} disabled={!!followLock(setting)} onUse={() => toDefault(p, setting)} className={rowButton} icon={<ResetIcon />} />
        )}
      </td>
    </tr>
  );
}

function VimsBlock({ project: p, savedHost, draft, status }: { project: Project; savedHost: HostView; draft: ProjectsDraft; status: FactoryStatus | undefined }) {
  const id = useId();
  const { hostAccess, hostReason, refused, nameOf, values, set, isChanged, isStale } = draft;
  const note = refused[p.id];
  const unended = note?.runs ? unendedRuns(note.runs, status, nameOf) : [];
  const listRuns = unended.length > 0;
  const overflow = values[keyVims(p.id)] === true;
  const finishing = overflow ? 0 : (status?.runs?.filter((r) => r.host?.kind === "vims").length ?? 0);
  const idle = status?.idle;
  const noteFor = (key: string) => <ProjectNote projectId={p.id} keys={[key]} draft={draft} />;
  return (
    <div className="px-3 pb-3">
      <div data-testid="vims-block" className="mt-1 border-t border-(--set-border) pt-3">
        <h4 className="text-xs font-semibold tracking-wide text-(--set-muted) uppercase">Vims</h4>
        {idle && <p className="mt-2 text-xs text-(--set-warn)">{`Idle: ${localTimes(idle)}`}</p>}
        <Row
          label="Overflow to Vims"
          help="When no machine has room, build this project's issues on Vims. It needs a Vims template. A run stays on the host it started on."
          htmlFor={`${id}-${p.id}-vims`}
          changed={isChanged(keyVims(p.id))}
          stale={isStale(keyVims(p.id))}
          note={
            <>
              {finishing > 0 && <p className="mt-1 text-xs text-(--set-muted)">{finishing === 1 ? "1 run still finishing on Vims" : `${finishing} runs still finishing on Vims`}</p>}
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
          <SettingInput
            id={`${id}-${p.id}-template`}
            aria-label={`Vims template for ${p.name}`}
            value={String(values[keyTemplate(p.id)])}
            disabled={!hostAccess.editable}
            onChange={(e) => set(p.id, keyTemplate(p.id), e.target.value)}
          />
        </Row>
        <Row label="Vims gate template" help="The Vims template the gate runs in." htmlFor={`${id}-${p.id}-gate`} changed={isChanged(keyGate(p.id))} stale={isStale(keyGate(p.id))} note={
            <>
              {noteFor(keyGate(p.id))}
              <LockedReason reason={hostReason} />
            </>
          }
        >
          <SettingInput
            id={`${id}-${p.id}-gate`}
            aria-label={`Vims gate template for ${p.name}`}
            value={String(values[keyGate(p.id)])}
            disabled={!hostAccess.editable}
            onChange={(e) => set(p.id, keyGate(p.id), e.target.value)}
          />
        </Row>
        <Row label="Vims login" help="The login Vims runs act as, written when Overflow to Vims is turned on from the Vims integration's login. It is not edited here." note={note?.vimsLogin && <p className="mt-1 text-xs text-(--set-err)">{note.message}</p>}>
          {savedHost.login === "" ? (
            <span data-testid="vims-login" className="text-xs text-(--set-dim)">
              written when Overflow to Vims is turned on
            </span>
          ) : (
            <span data-testid="vims-login" className="font-mono text-sm text-(--set-text)">
              {savedHost.login}
            </span>
          )}
        </Row>
      </div>
    </div>
  );
}

function ProjectPage({ project: p, heading, shown, draft, state, machines, logins, removal, renaming }: { project: Project; heading: Ref<HTMLHeadingElement>; shown: Shown | undefined; draft: ProjectsDraft; state: PageProps["state"]; machines: MachineView[]; logins: string[]; removal: Removal; renaming: Renaming }) {
  const id = useId();
  const status = state.factory?.[p.id];
  const { factoryAccess, factoryReason, refused, nameOf, hostOf, savedOf, now, values, set, hasDefault, followLock, isChanged, isStale, overridesOf, resetLock, resetAll } = draft;
  const saved = savedOf(p.id);
  const savedHost = hostOf(p.id);
  const note = refused[p.id];
  const noteFor = (...keys: string[]) => <ProjectNote projectId={p.id} keys={keys} draft={draft} />;
  const own = saved ? overridesOf(p.id, values).length : 0;
  const inheritable = SETTINGS.filter(hasDefault).length;
  const problems = shown?.facts.problems.filter((problem) => problem.line && problem.todo.act) ?? [];
  return (
    <section aria-label={p.name} id={`project-${p.id}`} className="@container min-w-0">
      <header className="flex flex-wrap items-center gap-x-4 gap-y-3 border-b border-(--set-border) bg-(--set-accent-wash) px-6 py-5 @max-xl:px-4">
        <div className="min-w-0 flex-1 basis-60">
          <h3 ref={heading} tabIndex={-1} className="flex items-center gap-3 text-[22px] font-semibold text-(--set-text)">
            <ProjectFace project={p.name} className="size-5 text-[9px]" />
            <span className="min-w-0 break-words">{p.name}</span>
          </h3>
          {saved && <p className="mt-1.5 text-[13px] text-(--set-muted)">{`${own} ${own === 1 ? "override" : "overrides"} · ${inheritable - own} inherited ${inheritable - own === 1 ? "setting" : "settings"}`}</p>}
        </div>
        <button type="button" disabled={own === 0 || !!resetLock(p)} onClick={() => resetAll(p)} className={largeButton}>
          Reset all to defaults
          <ResetIcon />
        </button>
        <ProjectMenu project={p} removal={removal} renaming={renaming} />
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
        {saved && [...new Set(SETTINGS.map((setting) => followLock(setting)))].map((reason) => <LockedReason key={reason ?? ""} reason={reason} className="mt-3" />)}
        <RemoveRefusal project={p} removal={removal} />
        <RenameRefusal project={p} renaming={renaming} />
        {note && note.key === undefined && !note.vimsLogin && (
          <p role="alert" className="mt-2 text-xs text-(--set-err)">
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
            {SETTINGS.map((setting) => (
              <SettingRow key={setting} project={p} saved={saved} setting={setting} draft={draft} state={state} machines={machines} logins={logins} />
            ))}
          </tbody>
        </table>
      ) : (
        <p className="px-6 py-4 text-xs text-(--set-dim)">The factory setting shows once the daemon&apos;s settings arrive.</p>
      )}
      <p className="flex items-center gap-2.5 border-t border-(--set-border) px-6 py-4 text-[13px] text-(--set-muted)">
        <InfoIcon className="text-(--set-dim)" />
        {`Overrides apply only to ${p.name}. Choose Use default to follow future changes to All projects.`}
      </p>
      <table aria-label={`Runs for ${p.name}`} className="w-full table-fixed border-collapse border-t border-(--set-border) text-left text-sm">
        <colgroup className="@max-3xl:hidden">
          <col className="w-6" />
          <col />
          <col className="w-28" />
          <col className="w-24" />
          <col className="w-20" />
          <col className="w-36" />
          <col className="w-28" />
        </colgroup>
        {hasRuns(status) && (
          <thead className="text-[13px] text-(--set-muted) @max-3xl:hidden">
            <tr className="border-b border-(--set-border)">
              <td />
              <th scope="col" className="py-3 pr-3 pl-4 font-medium">
                Run
              </th>
              {["Where", "Step", "Time", "Pull request"].map((column) => (
                <th key={column} scope="col" className="px-3 py-3 font-medium">
                  {column}
                </th>
              ))}
              <th scope="col" className="px-3 py-3 text-right font-medium">
                Workspace
              </th>
            </tr>
          </thead>
        )}
        <tbody className="@max-3xl:block [&>tr]:@max-3xl:w-full">
          <ChildRows status={status} machines={machines} name={nameOf} />
        </tbody>
      </table>
      <div className="text-sm">
        {saved && (
          <div className="px-5 pb-3">
            <Row label="Director login" help={HELP.director} htmlFor={`${id}-${p.id}-director`} changed={isChanged(keyDirector(p.id))} stale={isStale(keyDirector(p.id))} note={noteFor(keyDirector(p.id))}>
              <SettingInput
                id={`${id}-${p.id}-director`}
                aria-label={`Director login for ${p.name}`}
                value={String(values[keyDirector(p.id)])}
                disabled={!factoryAccess.editable}
                onChange={(e) => set(p.id, keyDirector(p.id), e.target.value)}
              />
              {saved.on && <CoverageLine login={saved.director ?? ""} state={state} machines={machines} readByActing />}
            </Row>
          </div>
        )}
        {saved && (
          <div className="px-3 pb-3">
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
          </div>
        )}
        {saved && savedHost && <VimsBlock project={p} savedHost={savedHost} draft={draft} status={status} />}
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
          <div className="px-3 pb-3">
            <FactoryConfigBlock project={p} own={saved} fleet={state.settings.factory ?? FACTORY_DEFAULTS} />
          </div>
        )}
      </div>
    </section>
  );
}


function AllowedMachines({ label, choices, chosen, line, disabled, onChange }: { label: string; choices: AllowedChoice[]; chosen: string[]; line: string; disabled: boolean; onChange: (ids: string[]) => void }) {
  return (
    <div>
      <p data-testid="allowed-machines" className="text-sm break-words text-(--set-text)">
        {line}
      </p>
      <div role="group" aria-label={label} className="mt-2 flex flex-wrap gap-x-4 gap-y-1.5">
        {choices.map((choice) => (
          <label key={choice.id} className="flex min-w-0 items-center gap-1.5 text-xs text-(--set-text)">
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
      <div className="px-3 pb-3">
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
      </div>
    );
  }
  const onlyOff = gate.waits_for.length > 0 || gate.refused !== "";
  const managerKey = keyReleaseManager(project.id);
  return (
    <div className="px-3 pb-3">
      <div data-testid="merge-queue-block" className="mt-1 border-t border-(--set-border) pt-3">
        <h4 className="text-xs font-semibold tracking-wide text-(--set-muted) uppercase">Merge queue</h4>
        <Row
          label="Mode"
          help="When I press: only a person's press adds a pull request to the queue. Automatic: a pull request that passed its gate and its review joins by itself."
          htmlFor={`${id}-mode`}
          {...marksOf(modeKey)}
          note={
            <>
              {gate.waits_for.length > 0 && <p className="mt-1 text-xs text-(--set-warn)">Waits for {gate.waits_for.join(", ")} to update.</p>}
              {gate.refused !== "" && <p className="mt-1 text-xs text-(--set-warn)">{gate.refused}</p>}
              {mode === "auto" && (
                <p className="mt-1 text-xs text-(--set-muted)">
                  Every pull request that passed its gate and its review joins by itself. Still waits for a person: one in a project with review: off, one taken out of the queue, and one the queue could not merge.
                </p>
              )}
              {noteFor(modeKey)}
              <LockedReason reason={locked} />
            </>
          }
        >
          <SettingSelect
            id={`${id}-mode`}
            aria-label={`Merge queue for ${project.name}`}
            value={mode}
            disabled={locked !== undefined}
            onChange={(e) => onChange(modeKey, e.target.value)}
            options={MERGE_QUEUES.map((o) => ({ ...o, disabled: onlyOff && o.value !== "off" }))}
          />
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
    </div>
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
      <div data-testid="factory-config-block" className="mt-3 border-t border-(--set-border) pt-3">
        <h4 className="text-xs font-semibold tracking-wide text-(--set-muted) uppercase">Factory config</h4>
        {read.isError && (
          <p role="alert" className="mt-2 text-xs text-(--set-err)">
            {read.error.message}
          </p>
        )}
        {read.data ? (
          <ConfigEditor project={project} loaded={read.data} onMoved={() => void read.refetch()} />
        ) : (
          read.isPending && <p className="mt-2 text-xs text-(--set-dim)">Loading…</p>
        )}
      </div>
    </>
  );
}

const effectTerm = "text-(--set-muted)";
const effectTag = "ml-2 rounded border border-(--set-border) px-1 text-[10px] tracking-wide text-(--set-muted) uppercase";

function InEffect({ project, own, fleet, loaded }: { project: Project; own: ProjectFactory | undefined; fleet: FactorySettings; loaded: FactoryConfig | undefined }) {
  const build = fleet.codex ?? { model: own?.model || fleet.model, effort: own?.effort || fleet.effort };
  const from = { model: !fleet.codex && own?.model ? "project" : "fleet", effort: !fleet.codex && own?.effort ? "project" : "fleet" };
  const heading = useId();
  return (
    <section aria-labelledby={heading} data-testid="in-effect-block" className="mt-1 border-t border-(--set-border) pt-3">
      <h4 id={heading} className="text-xs font-semibold tracking-wide text-(--set-muted) uppercase">
        In effect
      </h4>
      <dl className="mt-2 grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1 text-xs">
        <div className="contents">
          <dt className={effectTerm}>
            <Link to="/settings/$category" params={{ category: "factory" }} className="text-(--set-accent-text) hover:underline">
              Factory
            </Link>
          </dt>
          <dd className="text-(--set-text)">
            <span className="font-mono">{build.model}</span>
            {from.model !== from.effort && <span className={effectTag}>{from.model}</span>}
            <span className="font-mono">{` · ${build.effort}`}</span>
            <span className={effectTag}>{from.effort}</span>
          </dd>
        </div>
        <div className="contents">
          <dt className={effectTerm}>
            <Link to="/settings/$category" params={{ category: "factory" }} className="text-(--set-accent-text) hover:underline">
              Director
            </Link>
          </dt>
          <dd className="text-(--set-text)">
            <span className="font-mono">{`${DIRECTOR_MODEL} · ${own?.effort || fleet.effort}`}</span>
          </dd>
        </div>
        {loaded?.limits?.map((limit) => (
          <div key={limit.key} className="contents">
            <dt className={`${effectTerm} font-mono`}>{limit.key}</dt>
            <dd className="text-(--set-text)">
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
                <span className="text-(--set-ok)">Loads</span>
              ) : (
                <div className="text-(--set-warn)">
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
        <p className="mt-2 text-xs text-(--set-muted)">
          <code>factory.arbiter</code> is ignored. Turn rulings on in Settings → Director.
        </p>
      )}
      {loaded?.merge_notes?.map((note, i) => (
        <p key={i} className="mt-2 text-xs text-(--set-muted)">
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
        <ul role="alert" className="mt-1 space-y-0.5 text-xs text-(--set-err)">
          {refusal.map((line, i) => (
            <li key={i}>{line}</li>
          ))}
        </ul>
      )}
      {changed === loaded && (
        <div className="mt-1 text-xs text-(--set-warn)">
          <p>{`The config on ${loaded.branch} changed since you read it, and your edit does not have those changes. Propose change waits until you edit it again. It now reads:`}</p>
          <pre aria-label={`Factory config on ${loaded.branch}`} className="mt-1 max-h-64 overflow-auto rounded border border-(--set-border) bg-(--set-bg) p-2 font-mono whitespace-pre text-(--set-text)">
            {loaded.text}
          </pre>
        </div>
      )}
      {shown?.status === "success" && shown.data && (
        <p className="mt-1 flex items-center gap-1.5 text-xs text-(--set-text)">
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

const hasRuns = (status: FactoryStatus | undefined) => (status?.runs?.length ?? 0) + (status?.held_up?.length ?? 0) > 0;

function ChildRows({ status, machines, name }: { status: FactoryStatus | undefined; machines: MachineView[]; name: (id: string) => string }) {
  const runs = status?.runs ?? [];
  const held = status?.held_up ?? [];
  const empty = !status ? "No status yet." : !hasRuns(status) ? "No runs right now." : undefined;
  if (empty) {
    return (
      <tr data-child="" className={childRow}>
        <td className="@max-3xl:hidden" />
        <td colSpan={6} className={`${treeCell} text-(--set-dim)`}>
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
              <p className="break-words text-(--set-text)">{run.title}</p>
              <p className="text-(--set-dim)">{parts ? <Issue number={parts.issue} repo={parts} /> : <span>{run.run}</span>}</p>
            </td>
            <td className={`${childCell} break-words font-mono`}>
              <RunPlace run={run} name={name} />
            </td>
            <td className={`${childCell} text-(--set-accent-text)`}>{run.step}</td>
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
              {item.title && <p className="break-words text-(--set-text)">{item.title}</p>}
              <p className="text-(--set-dim)">{parts ? <Issue number={parts.issue} repo={parts} /> : <span>{item.run}</span>}</p>
            </td>
            <td className={`${childCell} break-words font-mono`}>{item.machine ? heldPlace(item.machine, name) : "—"}</td>
            <td className={`${childCell} ${stuck ? "text-(--set-err)" : "text-(--set-warn)"}`}>{stuck ? "stuck" : "needs info"}</td>
            <td className={childCell} />
            <td className={childCell}>
              <div className="flex min-w-0 items-center gap-2">
                {item.pr_url && number !== undefined && <PrLink url={item.pr_url} number={number} />}
                <span title={item.reason} className="line-clamp-3 min-w-0 break-words text-(--set-muted)">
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
    <p role="alert" className="mt-1 text-xs text-(--set-err)">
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
    <p role="alert" className="mt-1 text-xs text-(--set-err)">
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
      <label className="block text-xs text-(--set-muted)">
        Name
        <input ref={nameRef} name="name" autoComplete="off" spellCheck={false} value={name} onChange={(e) => typed(setName)(e.target.value)} placeholder="foundry" className={field} />
      </label>
      <label className="block text-xs text-(--set-muted)">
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
        <p role="alert" className="text-xs text-(--set-err)">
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
