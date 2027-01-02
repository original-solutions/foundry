import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useLocation, useNavigate } from "@tanstack/react-router";
import { Popover } from "radix-ui";
import { Fragment, useEffect, useId, useRef, useState, type FC, type ReactNode, type Ref } from "react";
import { factoryOverview, type FactoryStatus, type Project, type ProjectFactory } from "./api";
import { useComposerDrafts } from "./composerDraft";
import { coverage } from "./coverage";
import { DecidesDialog } from "./DecidesDialog";
import { factoryKey, useProjectFactory } from "./factory";
import type { MachineView } from "./fleet";
import { FACTORY_DEFAULTS } from "./generated/limits";
import type { ReviewMode } from "./generated/rest";
import { appInstallUrl, readFactory, needsActionOnProject, type Shown } from "./factoryReadout";
import { ModelPicker } from "./ModelPicker";
import { ChevronIcon, InfoIcon } from "./accountIcons";
import { MoreIcon } from "./icons";
import { button, largeButton, Modal } from "./Modal";
import { githubRepo, onGithub } from "./integrations";
import { projectSpot, readProject, readProjectPart, useLanding } from "./landing";
import { ProjectFace } from "./ProjectFace";
import { useRemoval, useRenaming, type Removal, type Renaming } from "./projectApi";
import { type AllowedChoice, allowedChoices, allowedLine, BUILDER_HELP, BUILDER_LABEL, builderChoices, COLUMNS, COUNCIL_GATES, COUNCIL_HELP, COUNCIL_LABEL, councilGateLabel, fleetKeyOf, followed, followValue, joinIds, keyBuilder, keyCouncil, keyDirector, keyMachines, keyMergeQueue, keyReleaseManager, keyVims, machinesWithoutBuilder, NOT_SET, PRIORITIES, reviewLines, type Setting, SETTING_HELP, SETTING_LABEL, settingKey, SETTINGS, settingText, splitIds } from "./projectFields";
import { keyFollows, keyOn, type Values } from "./projectSavePlan";
import { ResetIcon, StackIcon } from "./overrideIcons";
import { ReviewBar } from "./ReviewBar";
import { LockedReason, UseDefault } from "./SettingsFactory";
import { TodoLine } from "./SettingsFactoryStatus";
import { SettingEffort, SettingInput, SettingPick, SettingSelect } from "./SettingSelect";
import { changeMark, Page, pageAction, Row, type PageProps } from "./SettingsRow";
import { BranchIcon } from "./SplitTasks";
import { rightNow } from "./slots";
import type { Refusal } from "./reviewDiff";
import { useProjectsDraft, type CouncilSource, type ProjectsDraft, type ProjectsDraftProps } from "./useProjectsDraft";
import { focusRing } from "./AccountDialog";
import { FactoryConfigBlock, useFactoryConfig } from "./ProjectFactoryConfig";
import { AddProjectForm, RemoveButtons, RemoveRefusal, RenameForm, RenameRefusal } from "./ProjectForms";
import { MergeQueueBlock } from "./ProjectMergeQueue";
import { ChangedNote, ProjectNote } from "./ProjectNote";
import { ChildRows, hasRuns } from "./ProjectRuns";
import { VimsBlock } from "./ProjectVims";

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

const branchIcon = <BranchIcon className="size-3.5 shrink-0 text-(--set-accent-text)" />;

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
  const { building, freeing, gates, waiting, blocked } = rightNow([status]);
  const counted: [number, string][] = [
    [building, "building"],
    [freeing, "freeing up"],
    [gates, "in the gate"],
    [waiting, "ready"],
    [blocked, "blocked"],
  ];
  const parts = counted.filter(([count]) => count > 0).map(([count, what]) => `${count} ${what}`);
  if (parts.length > 0) return { line: parts.join(" · "), busy: building + freeing + gates > 0 };
  return { line: status.idle ? "idle" : "nothing ready", busy: false };
}

const claimsWork = (saved: ProjectFactory, now: Values, id: string) => now[keyOn(id)] === true || (!saved.on && now[keyVims(id)] === true);

function StatusLine({ id, shown, status, on, unread }: { id: string; shown: Shown | undefined; status: FactoryStatus | undefined; on: boolean | undefined; unread: string | undefined }) {
  if (on === undefined) return null;
  const problem = shown?.facts.problems.find((pr) => needsActionOnProject(shown.entry, pr));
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
  const queries = useQueryClient();
  const [asking, setAsking] = useState<{ of: string[]; resolve: (refusals: Refusal[]) => void }>();
  const saveOrAsk = (): Promise<Refusal[]> => {
    const of = projects.filter((p) => changes.some((c) => c.key === keyCouncil(p.id)) && draft.values[keyCouncil(p.id)] === "decides").map((p) => p.id);
    return of.length === 0 ? save() : new Promise((resolve) => setAsking({ of, resolve }));
  };
  const answer = (refusals: Refusal[]) => {
    setAsking(undefined);
    asking?.resolve(refusals);
  };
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
          <div className="text-right max-sm:text-left">{seeded && logins.length === 0 && <LoginHint logins={logins} current={defaults.login} machines={machines} />}</div>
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
      <ReviewBar changes={reviewLines(changes, projects, followers)} onSave={saveOrAsk} onDiscard={discard} stale={stale} onLook={look} />
      {asking && (
        <DecidesDialog
          projects={projects}
          of={asking.of}
          back="Projects"
          onConfirm={async () => {
            answer(await save());
            void queries.invalidateQueries({ queryKey: ["factory-config"] });
          }}
          onClose={() => answer([])}
        />
      )}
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
        <StatusLine id={`${described}-status`} shown={shown} status={status} on={saved ? claimsWork(saved, now, p.id) : undefined} unread={unread} />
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

function LoginHint({ logins, current, machines }: { logins: string[]; current: string; machines: MachineView[] }) {
  if (logins.some((login) => login !== current)) return null;
  const acting = machines.find((m) => m.acting === true);
  return (
    <p className="mt-1.5 text-xs text-(--set-dim)">
      To offer another login here, open {acting ? <Machines ids={[acting.id]} machines={machines} /> : "the coordinator"} in Settings → Machines, click Add login, then Sign in with GitHub. Or run <code className="rounded bg-(--set-raised) px-1 py-px font-mono text-(--set-text) select-all">foundryd secret set github:&lt;login&gt;</code> on the coordinator.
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

function ActsAsLine({ repo, status }: { repo: string; status: FactoryStatus | undefined }) {
  const credential = status?.credential;
  if (!status?.holds || !credential) return null;
  const on = githubRepo(repo);
  return (
    <p data-testid="acts-as" className="mt-1 text-xs break-words text-(--set-muted)">
      {credential.kind === "app" ? `Factory acts as ${credential.slug}[bot]. Sessions use this login.` : `Factory acts as ${credential.login}.`}
      {credential.kind === "login" && status.app_to_install && on && (
        <>
          {" "}
          <a href={appInstallUrl(status.app_to_install)} target="_blank" rel="noreferrer" className="text-(--set-accent-text) hover:underline">
            Install GitHub App ↗
          </a>
          {` Add ${on.owner}/${on.repo} on GitHub. An owner of the organisation may have to approve it.`}
        </>
      )}
    </p>
  );
}

interface DefaultRowProps {
  label: string;
  help: string;
  byDefault: string;
  inherited: boolean;
  overridden: boolean;
  mark: ReturnType<typeof changeMark>;
  notes: ReactNode;
  value: ReactNode;
  action: ReactNode;
  focusable?: Ref<HTMLTableRowElement>;
}

function DefaultRow({ label, help, byDefault, inherited, overridden, mark, notes, value, action, focusable }: DefaultRowProps) {
  return (
    <tr ref={focusable} tabIndex={focusable ? -1 : undefined} {...mark.attributes} className={`border-b border-(--set-border) last:border-b-0 @max-xl:grid @max-xl:grid-cols-[minmax(0,1fr)_auto] @max-xl:items-center @max-xl:gap-x-3 @max-xl:gap-y-2.5 @max-xl:px-4 @max-xl:py-4 ${focusable ? `-outline-offset-2 ${focusRing}` : ""} ${overridden ? "bg-(--set-accent-wash)" : ""} ${mark.className}`}>
      <td className="px-6 py-4 align-middle @max-xl:col-span-2 @max-xl:p-0">
        <p className="text-[15px] font-semibold text-(--set-text)">{label}</p>
        <p className="mt-1 text-[13px] text-(--set-muted)">{help}</p>
        {notes}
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
      <td className={`px-2 py-4 align-middle @max-xl:order-last @max-xl:col-span-2 @max-xl:p-0 ${inherited ? "@max-xl:hidden" : ""}`}>{inherited ? <span className="text-[15px] text-(--set-muted)">Inherited</span> : value}</td>
      <td className="py-4 pr-6 pl-2 text-right align-middle @max-xl:p-0">{action}</td>
    </tr>
  );
}

function OverrideButton({ label, disabled, onOverride }: { label: string; disabled: boolean; onOverride: () => void }) {
  return (
    <button type="button" disabled={disabled} aria-label={`Override ${label}`} onClick={onOverride} className={rowButton}>
      Override
      {branchIcon}
    </button>
  );
}

function SettingRow({ project: p, saved, factoryOn, status, setting, draft, state, machines, logins }: { project: Project; saved: ProjectFactory; factoryOn: boolean; status: FactoryStatus | undefined; setting: Setting; draft: ProjectsDraft; state: PageProps["state"]; machines: MachineView[]; logins: string[] }) {
  const { values, defaults, valueOf, hasDefault, lockOf, followLock, isChanged, isStale, followsIn, override, toDefault } = draft;
  const keys = [settingKey[setting](p.id), ...(followed(setting) ? [keyFollows(p.id, setting)] : [])];
  const inherited = followsIn(p.id, setting, values);
  const label = SETTING_LABEL[setting];
  return (
    <DefaultRow
      label={label}
      help={SETTING_HELP[setting]}
      byDefault={hasDefault(setting) ? settingText(setting, followValue(setting, defaults), defaults) : NOT_SET}
      inherited={inherited}
      overridden={!inherited && hasDefault(setting)}
      mark={changeMark({ changed: keys.some(isChanged), stale: keys.some(isStale) })}
      notes={
        <>
          {setting === "login" && factoryOn && <ActsAsLine repo={p.repo} status={status} />}
          {setting === "login" && saved.on && saved.logins.map((login) => <CoverageLine key={login} login={login} state={state} machines={machines} />)}
          {setting === "login" && !inherited && <LoginHint logins={logins} current={valueOf(p.id, setting)} machines={machines} />}
          <ProjectNote projectId={p.id} keys={keys} draft={draft} />
        </>
      }
      value={<OverrideControl project={p} setting={setting} draft={draft} logins={logins} />}
      action={
        inherited ? (
          <OverrideButton label={label} disabled={!!lockOf(setting, false)} onOverride={() => override(p, setting)} />
        ) : (
          <UseDefault label={label} disabled={!!followLock(setting)} onUse={() => toDefault(p, setting)} className={rowButton} icon={<ResetIcon />} />
        )
      }
    />
  );
}

const FILE_REVIEW: Record<ReviewMode, string> = { council: "Decides", shadow: "Advises", "review-gate": "Off", off: "No review" };

type ConfigRead = ReturnType<typeof useFactoryConfig>;

const doesNotLoad = ({ data }: ConfigRead) => !!data && !data.review_set && data.text !== "" && data.errors.length > 0;

function councilSource(file: ConfigRead): CouncilSource {
  if (file.data?.review_set) return "file";
  const unread = file.isEnabled && file.isPending;
  return unread || file.isError || doesNotLoad(file) ? "unread" : "page";
}

function UnreadConfig({ file, onRetry }: { file: ConfigRead; onRetry: () => void }) {
  const reading = file.isFetching || file.isPending;
  const answered = !file.isPending || file.errorUpdateCount > 0;
  const retry = () => {
    onRetry();
    void file.refetch();
  };
  return (
    <div className="text-[13px] text-(--set-muted)">
      <div role="status">
        {reading ? (
          <p>Checking .dw/config.yml…</p>
        ) : (
          <div className="break-words text-(--set-err)">
            <p>{file.isError ? "Foundry could not read .dw/config.yml, which may set this." : ".dw/config.yml does not load, so Foundry cannot tell whether it sets this."}</p>
            {file.isError && <p className="mt-1">{file.error.message}</p>}
          </div>
        )}
      </div>
      {answered && (
        <button type="button" aria-disabled={reading || undefined} onClick={() => !reading && retry()} className={`mt-1 rounded-sm font-semibold text-(--set-accent-text) aria-disabled:opacity-50 ${focusRing}`}>
          Try again
        </button>
      )}
    </div>
  );
}

function CouncilRow({ project: p, draft, file, source }: { project: Project; draft: ProjectsDraft; file: ConfigRead; source: CouncilSource }) {
  const { values, set, councilLock, councilDefault, ownsCouncil, markOf } = draft;
  const unknown = source === "unread";
  const row = useRef<HTMLTableRowElement>(null);
  const [retried, setRetried] = useState(false);
  const readAgain = retried && !unknown;
  useEffect(() => {
    if (readAgain && document.activeElement === document.body) row.current?.focus({ preventScroll: true });
  }, [readAgain]);
  const key = keyCouncil(p.id);
  const own = String(values[key]);
  const fromFile = source === "file" ? file.data?.review : undefined;
  const overridden = !fromFile && ownsCouncil(p.id, values);
  const locked = !!councilLock || unknown;
  const options = COUNCIL_GATES.some((o) => o.value === own) ? COUNCIL_GATES : [...COUNCIL_GATES, { value: own, label: councilGateLabel(own) }];
  const start = COUNCIL_GATES.some((o) => o.value === councilDefault) ? councilDefault : "advises";
  return (
    <DefaultRow
      focusable={row}
      label={COUNCIL_LABEL}
      help={COUNCIL_HELP}
      byDefault={councilGateLabel(councilDefault)}
      inherited={!fromFile && !overridden && !unknown}
      overridden={overridden}
      mark={markOf(key)}
      notes={
        <>
          <p role="status" className="sr-only">
            {readAgain && (source === "file" ? "Foundry read .dw/config.yml. It sets this." : "Foundry read .dw/config.yml. It does not set this.")}
          </p>
          {!fromFile && file.data?.review === "off" && <p className="mt-1 text-[13px] text-(--set-muted)">This project has no review.</p>}
          {!fromFile && <LockedReason reason={councilLock} />}
          <ProjectNote projectId={p.id} keys={[key]} draft={draft} />
        </>
      }
      value={
        <>
          {fromFile && <p className="text-[15px] text-(--set-text)">{FILE_REVIEW[fromFile]}</p>}
          {fromFile && <p className="mt-1 text-[13px] text-(--set-muted)">Set in .dw/config.yml</p>}
          {overridden && <SettingSelect aria-label={`${COUNCIL_LABEL} for ${p.name}`} tone="override" value={own} disabled={locked} onChange={(e) => set(p.id, key, e.target.value)} options={options} />}
          {unknown && <UnreadConfig file={file} onRetry={() => setRetried(true)} />}
        </>
      }
      action={
        fromFile ? null : overridden ? (
          <UseDefault label={COUNCIL_LABEL} disabled={locked} onUse={() => set(p.id, key, "")} className={rowButton} icon={<ResetIcon />} />
        ) : (
          <OverrideButton label={COUNCIL_LABEL} disabled={locked} onOverride={() => set(p.id, key, start)} />
        )
      }
    />
  );
}

function BuilderRow({ project: p, draft, state, machines }: { project: Project; draft: ProjectsDraft; state: PageProps["state"]; machines: MachineView[] }) {
  const { now, values, set, builderLock, markOf } = draft;
  const row = useRef<HTMLTableRowElement>(null);
  useLanding(row, "build-workflow", readProjectPart);
  const key = keyBuilder(p.id);
  const builder = String(values[key]);
  const allowed = splitIds(values[keyMachines(p.id)]);
  const lacking = machinesWithoutBuilder(machines, allowed, state.held, builder);
  const gateless = builder === "" ? [] : machinesWithoutBuilder(machines, allowed, state.held, "");
  const mark = markOf(key);
  const choices = builderChoices(machines, allowed, state.held, [String(now[key]), builder]);
  return (
    <tr ref={row} {...mark.attributes} className={`border-b border-(--set-border) last:border-b-0 @max-xl:grid @max-xl:gap-y-2.5 @max-xl:px-4 @max-xl:py-4 ${builder === "" ? "" : "bg-(--set-accent-wash)"} ${mark.className}`}>
      <td className="px-6 py-4 align-middle @max-xl:p-0">
        <p className="text-[15px] font-semibold text-(--set-text)">{BUILDER_LABEL}</p>
        <p className="mt-1 text-[13px] text-(--set-muted)">{BUILDER_HELP}</p>
        <LockedReason reason={builderLock} />
        <ProjectNote projectId={p.id} keys={[key]} draft={draft} />
      </td>
      <td className="px-2 py-4 align-middle text-[15px] text-(--set-muted) @max-xl:hidden">Set per project</td>
      <td colSpan={2} data-land={projectSpot(p.id, "build-workflow")} className="py-4 pr-6 pl-2 align-middle @max-xl:p-0">
        <SettingSelect aria-label={`${BUILDER_LABEL} for ${p.name}`} tone={builder === "" ? "plain" : "override"} value={builder} disabled={!!builderLock} onChange={(e) => set(p.id, key, e.target.value)} options={choices} />
        {lacking.length > 0 && (
          <p data-testid="builder-lacking" className="mt-1.5 text-xs text-(--set-warn)">
            Not on <Machines ids={lacking} machines={machines} />. A build goes only to a machine that has it.
          </p>
        )}
        {gateless.length > 0 && (
          <p data-testid="builder-gate" className="mt-1.5 text-xs text-(--set-warn)">
            No factory-build on <Machines ids={gateless} machines={machines} />. A gate that runs its checks on a machine still needs it.
          </p>
        )}
      </td>
    </tr>
  );
}

function ProjectPage({ project: p, heading, shown, draft, state, machines, logins, removal, renaming }: { project: Project; heading: Ref<HTMLHeadingElement>; shown: Shown | undefined; draft: ProjectsDraft; state: PageProps["state"]; machines: MachineView[]; logins: string[]; removal: Removal; renaming: Renaming }) {
  const id = useId();
  const status = state.factory?.[p.id];
  const { factoryAccess, factoryReason, refused, nameOf, hostOf, savedOf, now, values, set, hasDefault, followLock, isChanged, isStale, overridesOf, ownsCouncil, resetLock, resetAll } = draft;
  const saved = savedOf(p.id);
  const savedHost = hostOf(p.id);
  const note = refused[p.id];
  const noteFor = (...keys: string[]) => <ProjectNote projectId={p.id} keys={keys} draft={draft} />;
  const settingsOwned = saved ? overridesOf(p.id, values).length : 0;
  const file = useFactoryConfig(p.id, onGithub(p.repo));
  const source = councilSource(file);
  const own = settingsOwned + (saved && source !== "file" && ownsCouncil(p.id, values) ? 1 : 0);
  const inherited = SETTINGS.filter(hasDefault).length - settingsOwned;
  const problems = shown?.facts.problems.filter((problem) => needsActionOnProject(shown.entry, problem)) ?? [];
  return (
    <section aria-label={p.name} id={`project-${p.id}`} className="@container min-w-0">
      <header className="flex flex-wrap items-center gap-x-4 gap-y-3 border-b border-(--set-border) bg-(--set-accent-wash) px-6 py-5 @max-xl:px-4">
        <div className="min-w-0 flex-1 basis-60">
          <h3 ref={heading} tabIndex={-1} className="flex items-center gap-3 text-[22px] font-semibold text-(--set-text)">
            <ProjectFace project={p.name} className="size-5 text-[9px]" />
            <span className="min-w-0 break-words">{p.name}</span>
          </h3>
          {saved && <p className="mt-1.5 text-[13px] text-(--set-muted)">{`${own} ${own === 1 ? "override" : "overrides"} · ${inherited} inherited ${inherited === 1 ? "setting" : "settings"}`}</p>}
        </div>
        <Link to="/settings/projects/$project/workflow" params={{ project: p.id }} className={`${largeButton} hover:bg-(--set-raised)`}>
          Workflow
        </Link>
        <button type="button" disabled={own === 0 || !!resetLock(p, source)} onClick={() => resetAll(p, source)} className={largeButton}>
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
              <SettingRow key={setting} project={p} saved={saved} factoryOn={claimsWork(saved, now, p.id)} status={shown?.status ?? status} setting={setting} draft={draft} state={state} machines={machines} logins={logins} />
            ))}
            <CouncilRow key={p.id} project={p} draft={draft} file={file} source={source} />
            <BuilderRow project={p} draft={draft} state={state} machines={machines} />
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
