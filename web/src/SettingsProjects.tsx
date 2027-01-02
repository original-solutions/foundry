import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useLocation, useNavigate } from "@tanstack/react-router";
import { Popover } from "radix-ui";
import { useEffect, useId, useRef, useState, type FC, type ReactNode, type Ref } from "react";
import { factoryOverview, type FactoryStatus, type Project, type ProjectFactory } from "./api";
import { CheckIcon, InfoIcon, PlusIcon } from "./accountIcons";
import { focusRing, outlined, usePhone } from "./AccountDialog";
import { useComposerDrafts } from "./composerDraft";
import { ConfigButton, useConfigChecks } from "./CreateConfig";
import { DecidesDialog } from "./DecidesDialog";
import { factoryKey, useProjectFactory } from "./factory";
import { readFactory, type Shown } from "./factoryReadout";
import type { MachineView } from "./fleet";
import { FACTORY_DEFAULTS } from "./generated/limits";
import type { ReviewMode } from "./generated/rest";
import { onGithub } from "./integrations";
import { projectSpot, readProject, readProjectPart, useLanding } from "./landing";
import { phoneButton, PhoneHeading } from "./MachinePhone";
import { useMeasuredWidth } from "./media";
import { button, compactButton, linkButton, Modal } from "./Modal";
import { useRemoval, useRenaming, type Removal, type Renaming } from "./projectApi";
import { ProjectChip } from "./ProjectChip";
import { ActsAsLine, CoverageLine, DefaultControl, LoginHint, Machines, OverrideControl } from "./ProjectControls";
import { FactoryConfigBlock, useFactoryConfig } from "./ProjectFactoryConfig";
import { type AllowedChoice, allowedChoices, allowedLine, BUILDER_HELP, BUILDER_LABEL, builderChoices, COLUMNS, COUNCIL_GATES, COUNCIL_HELP, COUNCIL_LABEL, councilGateLabel, heldLogins, joinIds, keyBuilder, keyCouncil, keyDirector, keyMachines, keyMergeQueue, keyReleaseManager, machinesWithoutBuilder, reviewLines, type Setting, SETTING_HELP, SETTING_LABEL, SETTINGS, splitIds } from "./projectFields";
import { AddProjectForm, RemoveButtons, RemoveRefusal, RenameForm, RenameRefusal } from "./ProjectForms";
import { ArrowIcon16, BranchIcon, GitHubIcon17, InheritIcon, LayersIcon20, MoreIcon18, ResetIcon14 } from "./projectIcons";
import { MergeQueueBlock } from "./ProjectMergeQueue";
import { ProjectNote } from "./ProjectNote";
import { ChildRows, hasRuns } from "./ProjectRuns";
import { claimsWork, counted, lacksConfig, problemsOf, projectStatus, rowSettings, settingOn, type StatusWords } from "./projectStatus";
import { ProjectStatusLine } from "./ProjectStatusLine";
import { type DefaultRowProps, PhoneDefaultRow, PhoneLinks, phoneLined, PhoneProjects, PhoneSetting } from "./ProjectsPhone";
import { VimsBlock } from "./ProjectVims";
import { ReviewBar } from "./ReviewBar";
import type { Refusal } from "./reviewDiff";
import { LockedReason, UseDefault } from "./SettingsFactory";
import { TodoLine } from "./SettingsFactoryStatus";
import { SettingInput, SettingSelect } from "./SettingSelect";
import { changeMark, Page, pageAction, Row, type PageProps } from "./SettingsRow";
import { type CouncilSource, useProjectsDraft, type ProjectsDraft, type ProjectsDraftProps } from "./useProjectsDraft";
import { ArrowLeftIcon, ArrowUpRightIcon, ChevronRightIcon } from "./workflowIcons";

const HELP = {
  director:
    "Only for rulings on review-gate findings: the GitHub login the Director posts them under. Answers and retries need no login. It needs write access to the repo. It must not be one of the project's GitHub logins or an instructor.",
  machines: "Only these machines build this project and run its gate. When none of them can take an issue, it waits, and it does not overflow to Vims. A run already going keeps its machine.",
};

const PRIORITY_LINE = "Priority: a free slot goes to the project furthest below its share. High takes about twice Normal's share, Low about half.";
const PHONE_BELOW = 640;
const card = `rounded-xl bg-(--set-card) ${outlined}`;
const plainButton = `${compactButton} px-[11px]! text-[13px]! ${focusRing}`;
const listGrid = "[--add-right:calc(var(--tail)+4*var(--col)+12px)] [--col:112px] [--pick:104px] [--tail:32px] @min-[62.5rem]:[--col:160px] @min-[62.5rem]:[--pick:134px] @min-[62.5rem]:[--tail:70px]";
const listColumns = "grid grid-cols-[minmax(0,1fr)_repeat(4,var(--col))_var(--tail)]";

export const SettingsProjects: FC<PageProps> = ({ state, machines, here }) => {
  const projects = state.settings.projects;
  const context = useProjectFactory();
  const body = useRef<HTMLDivElement>(null);
  const width = useMeasuredWidth(body);
  const phone = usePhone();
  const small = phone || (!!width && width < PHONE_BELOW);
  const spot = readProject(useLocation({ select: (l) => l.hash }))?.mark;
  const open = projects.find((p) => projectSpot(p.id) === spot);
  const removal = useRemoval();
  const renaming = useRenaming();
  const [menuOf, setMenuOf] = useState<string | null>(null);
  if (menuOf !== null && menuOf !== open?.id) setMenuOf(null);
  const menu = open && <ProjectMenu project={open} removal={removal} renaming={renaming} open={menuOf === open.id} setOpen={(opened) => setMenuOf(opened ? open.id : null)} />;
  const [adding, setAdding] = useState(false);
  const add = <AddButton small={small} adding={adding} onAdd={() => setAdding(true)} />;
  return (
    <div ref={body} className={small ? "[&_h2]:text-[26px] [&_h2]:pl-px [&_h2]:font-normal" : "-mt-px"}>
      <Page
        title={small && open ? open.name : "Projects"}
        intro={small ? undefined : "Set defaults for current and future projects. Select a project to override individual settings."}
        action={small && open ? <div className="-my-1">{menu}</div> : small && projects.length > 0 ? undefined : add}
      >
        {projects.length === 0 && <p className="text-(--set-dim)">No projects yet.</p>}
        <Blocks projects={projects} context={context} state={state} machines={machines} here={here} small={small} measured={width !== undefined} selected={open} spot={spot} add={add} menu={menu} removal={removal} renaming={renaming} />
      </Page>
      <AddProject adding={adding} setAdding={setAdding} />
    </div>
  );
};

function AddButton({ small, adding, onAdd }: { small: boolean; adding: boolean; onAdd: () => void }) {
  return (
    <button type="button" aria-haspopup="dialog" aria-expanded={adding} onClick={onAdd} className={small ? `-my-2 flex min-w-[91px] items-center gap-px py-2 text-[13px] font-semibold text-(--set-accent-text) ${focusRing}` : pageAction}>
      {!small && <PlusIcon />}
      {small ? "Add project" : <span className="pt-px">Add project</span>}
      {small && <PlusIcon />}
    </button>
  );
}

function AddProject({ adding, setAdding }: { adding: boolean; setAdding: (adding: boolean) => void }) {
  const drafts = useComposerDrafts();
  const navigate = useNavigate();
  return (
    <Modal
      open={adding}
      onOpenChange={setAdding}
      wide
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
  );
}

interface BlocksProps extends ProjectsDraftProps {
  small: boolean;
  measured: boolean;
  selected: Project | undefined;
  spot: string | undefined;
  add: ReactNode;
  menu: ReactNode;
  removal: Removal;
  renaming: Renaming;
}

function Blocks({ small, measured, selected, spot, add, menu, removal, renaming, ...props }: BlocksProps) {
  const { projects, context, state, machines, here } = props;
  const draft = useProjectsDraft(props);
  const { fleetRefusal, nameOf, seeded, savedOf, now, changes, stale, discard, save, look, defaults, lockOf, followers, overridden } = draft;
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
  const checks = useConfigChecks(selected !== undefined);
  const navigate = useNavigate();
  const openProject = (projectId: string | undefined) => void navigate({ to: ".", search: (s) => s, hash: projectId === undefined ? "" : projectSpot(projectId) });
  const heading = useRef<HTMLElement>(null);
  const last = useRef(spot);
  const { data: overview, isError: unreadable } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, retry: false });
  const unread = overview ? undefined : unreadable ? "status could not be read" : "reading status…";
  const reading = readFactory(overview, state.factory, state.settings, nameOf);
  const shownBy = (p: Project) => reading.shown.find((r) => r.entry.id === p.id);
  const logins = heldLogins(state.held, machines);
  const fleet = { state, machines, here };
  const wordsOf = (p: Project) => projectStatus({ project: p, saved: savedOf(p.id), now, shown: shownBy(p), status: state.factory?.[p.id], unread });
  useEffect(() => {
    const was = last.current;
    if (was === spot) return;
    last.current = spot;
    if (document.activeElement && document.activeElement !== document.body) return;
    if (selected) heading.current?.focus();
    else document.querySelector<HTMLElement>(`[data-opens="${CSS.escape(was ?? "")}"]`)?.focus();
  }, [spot, selected]);

  const configOf = (p: Project) => {
    const shown = shownBy(p);
    return shown && lacksConfig(shown) ? <ConfigButton shown={shown} fleet={fleet} checks={checks} place={small ? "block" : "row"} /> : undefined;
  };
  const rowOf = (p: Project, chosen?: boolean) => <ProjectRow key={p.id} project={p} projects={projects} chosen={chosen === true} compact={chosen !== undefined} onPick={() => openProject(p.id)} words={wordsOf(p)} config={configOf(p)} draft={draft} />;
  const loginHint = seeded && logins.length === 0 && <LoginHint logins={logins} current={defaults.login} machines={machines} />;
  const notices = (
    <>
      {[...new Set(SETTINGS.map((setting) => lockOf(setting, true)))].map((reason) => (
        <LockedReason key={reason ?? ""} reason={reason} className="mt-2" />
      ))}
      {fleetRefusal && (
        <p role="alert" className="mt-2 text-xs text-(--set-err)">
          {fleetRefusal.message}
        </p>
      )}
    </>
  );
  const parts = selected && { project: selected, shown: shownBy(selected), draft, state, machines, logins, menu, removal, renaming };

  const allProjects = (
    <button type="button" onClick={() => openProject(undefined)} className={`flex min-w-[105px] shrink-0 items-center gap-2 font-medium text-(--set-accent-text) hover:underline ${focusRing}`}>
      <ArrowLeftIcon size={17} />
      All projects
    </button>
  );

  return (
    <>
      {projects.length > 0 && !selected && small && (
        <PhoneProjects
          projects={projects}
          draft={draft}
          counted={!!context}
          logins={logins}
          wordsOf={wordsOf}
          configOf={configOf}
          onPick={openProject}
          add={add}
          notices={
            <>
              {loginHint}
              {notices}
            </>
          }
          priority={PRIORITY_LINE}
        />
      )}
      {projects.length > 0 && !selected && !small && (
        <>
          <div className="flex min-h-[43px] items-center gap-x-[18px] pt-2">
            <h3 className="-mt-0.5 min-w-[82px] text-base leading-[normal] font-semibold whitespace-nowrap text-(--set-text)">{counted(projects.length, "project", "projects")}</h3>
            {context && <span className="mt-0.5 min-w-0 truncate text-[13px] text-(--set-muted)">{`${counted(projects.length - overridden, "uses", "use")} every default · ${counted(overridden, "has overrides", "have overrides")}`}</span>}
            <span className="ml-auto flex shrink-0 items-center gap-[23px]">
              <span className="min-w-[128px] text-[13px] font-medium text-(--set-muted)">Default GitHub login</span>
              <span>
                <DefaultControl setting="login" label="Default GitHub login" draft={draft} logins={logins} look="scope" icon={<GitHubIcon17 />} className="w-[199px]" />
              </span>
            </span>
          </div>
          {loginHint}
          {notices}
          <div className="@container mt-[23px]">
            <div className={`overflow-hidden pb-px ${card} ${listGrid}`}>
              <div className={`min-h-[103px] bg-(--set-raised) ${listColumns}`}>
                <AllProjects sub="Select a project to edit its settings." />
                {COLUMNS.map((setting) => (
                  <div key={setting} className="min-w-0 pt-[17px] pb-3">
                    <p className="pl-1.5 text-xs leading-[15px] font-semibold text-(--set-muted)">{SETTING_LABEL[setting]}</p>
                    <div className="mt-2.5 w-(--pick)">
                      <DefaultControl setting={setting} label={`${SETTING_LABEL[setting]} for all projects`} draft={draft} logins={logins} className="w-[calc(100%+2px)]" />
                    </div>
                  </div>
                ))}
              </div>
              <div className="[&>*:last-child_[data-rail]]:before:bottom-1/2">{projects.map((p) => rowOf(p))}</div>
            </div>
          </div>
          <div className="mt-[21px] flex flex-wrap items-center gap-x-[33px] gap-y-2 text-xs font-medium text-(--set-muted)">
            <span className="flex min-w-[100px] items-center gap-2">
              <InheritIcon size={15} className="-mt-px text-(--set-rail)" />
              Uses default
            </span>
            <span className="flex items-center gap-2">
              <BranchIcon size={15} className="-mt-px text-(--set-accent-text)" />
              Project override
            </span>
          </div>
          <p className="mt-5 text-xs leading-[17px] text-(--set-dim)">{PRIORITY_LINE}</p>
          <nav aria-label="Related settings" className="mt-[26px] flex flex-wrap gap-x-10 gap-y-3 [&>a:nth-child(2)]:-mr-0.5 [&>a:nth-child(3)]:min-w-[136px]">
            <PageLink category="director">Director responses</PageLink>
            <PageLink category="credentials">GitHub logins</PageLink>
            <PageLink category="factory">Factory settings</PageLink>
          </nav>
        </>
      )}
      {parts && (
        <>
          {small ? (
            <nav aria-label="Breadcrumb" className="-mt-3 mb-6 hidden text-sm min-[720px]:flex">
              {allProjects}
            </nav>
          ) : (
            <div className="flex min-h-[43px] pt-2 pr-[7px] items-center justify-between gap-4">
              <nav aria-label="Breadcrumb" className="flex min-w-0 items-center text-sm">
                {allProjects}
                <span className="ml-[11px] min-w-0 truncate font-semibold text-(--set-text)" title={parts.project.name}>
                  {`/ ${parts.project.name}`}
                </span>
              </nav>
              {changes.length === 0 && (
                <span className="flex min-w-[152px] shrink-0 items-center gap-[7px] text-[13px] text-(--set-muted)">
                  <CheckIcon />
                  No pending changes
                </span>
              )}
            </div>
          )}
          <div className={small ? "" : "@container mt-[23px]"}>
            <div className={small ? "" : "grid grid-cols-[minmax(0,1fr)] @min-[60rem]:grid-cols-[300px_minmax(0,1fr)] @min-[68rem]:grid-cols-[380px_minmax(0,1fr)]"}>
              {!small && (
                <div className={`relative z-10 hidden overflow-hidden rounded-r-none pb-px [--add-right:18px] @min-[60rem]:col-start-1 @min-[60rem]:row-start-1 @min-[60rem]:block ${card}`}>
                  <button type="button" onClick={() => openProject(undefined)} className={`flex h-[103px] items-start w-full bg-(--set-raised) text-left ${focusRing} -outline-offset-2`}>
                    <AllProjects sub="Return to shared defaults" />
                  </button>
                  {projects.map((p) => rowOf(p, p.id === parts.project.id))}
                </div>
              )}
              <OpenProject {...parts} small={small} measured={measured} heading={heading} />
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

function AllProjects({ sub }: { sub: string }) {
  return (
    <span className="block min-w-0 pt-6 pr-3 pl-5">
      <span className="flex items-center gap-3 text-[18px] leading-[22px] font-semibold text-(--set-text)">
        <LayersIcon20 className="relative top-px text-(--set-accent-text)" />
        All projects
      </span>
      <span className="mt-3.5 block truncate text-[13px] leading-4 font-medium text-(--set-muted)">{sub}</span>
    </span>
  );
}

const LINK_WIDTH = { director: "min-w-[154px]", credentials: "min-w-[127px]", factory: "min-w-[135px]" };

function PageLink({ category, children }: { category: "director" | "credentials" | "factory"; children: ReactNode }) {
  return (
    <Link to="/settings/$category" params={{ category }} className={`flex items-center justify-between gap-2 text-[13px] leading-4 font-semibold text-(--set-accent-text) hover:underline ${focusRing} ${LINK_WIDTH[category]}`}>
      {children}
      <ArrowUpRightIcon size={16} />
    </Link>
  );
}

function ProjectRow({ project: p, projects, chosen, compact, onPick, words, config, draft }: { project: Project; projects: Project[]; chosen: boolean; compact: boolean; onPick: () => void; words: StatusWords | undefined; config: ReactNode; draft: ProjectsDraft }) {
  const { savedOf, hasDefault, shownOf, overridesOf, values } = draft;
  const saved = savedOf(p.id);
  const { council, described: settings } = rowSettings(draft, p.id);
  const unlisted = saved ? overridesOf(p.id, values).filter((setting) => !COLUMNS.includes(setting)) : [];
  const beside = [...unlisted.map((setting) => `${SETTING_LABEL[setting]}: ${shownOf(p.id, setting)}`), ...council].join(", ");
  const described = `${p.id}-about`;
  const Arrow = chosen ? ArrowIcon16 : ChevronRightIcon;
  return (
    <div className={`relative border-t border-(--set-border) ${chosen ? "bg-(--set-accent-wash)" : ""}`}>
      <button
        type="button"
        aria-current={chosen || undefined}
        aria-label={`Edit ${p.name}`}
        aria-describedby={`${described}-status ${described}-settings`}
        data-opens={projectSpot(p.id)}
        onClick={onPick}
        className={`group h-16 w-full text-left ${compact ? "grid grid-cols-[minmax(0,1fr)_34px]" : listColumns} ${chosen ? "before:absolute before:-top-px before:bottom-0 before:left-0 before:w-[3px] before:bg-(--set-accent)" : "hover:bg-(--set-accent-wash)"} ${focusRing} -outline-offset-2`}
      >
        <span className={`min-w-0 pt-[11px] pl-5 ${config ? (compact ? "pr-[82px]" : "pr-[110px]") : "pr-3"}`}>
          <span className="flex h-[19px] min-w-0 items-center gap-2">
            <ProjectChip id={p.id} projects={projects} />
            <span className="truncate text-[13px] leading-4 font-semibold text-(--set-text)" title={p.repo}>
              {p.name}
            </span>
            {!compact && beside && (
              <span aria-hidden title={beside} className="ml-1 flex max-w-max min-w-3.5 flex-1 items-center gap-1.5 overflow-hidden text-xs leading-4 font-medium text-(--set-accent-text)">
                <BranchIcon size={14} />
                <span className="truncate">{beside}</span>
              </span>
            )}
          </span>
          <ProjectStatusLine id={`${described}-status`} words={words} className="mt-1.5" />
          {saved && (
            <span id={`${described}-settings`} className="sr-only">
              {settings}
            </span>
          )}
        </span>
        {!compact && COLUMNS.map((setting) => <Mark key={setting} plain={!hasDefault(setting)} shown={saved ? shownOf(p.id, setting) : undefined} />)}
        <span className={`flex items-center justify-end gap-2 text-xs font-semibold ${compact ? "pr-[18px]" : "pr-3 @min-[62.5rem]:pr-7"} ${chosen ? "text-(--set-accent-text)" : "text-(--set-muted) group-hover:text-(--set-accent-text)"}`}>
          {!compact && <span className="hidden min-w-6 @min-[62.5rem]:group-hover:inline">Edit</span>}
          {!compact && <ArrowIcon16 className="relative -top-px hidden group-hover:block" />}
          {(!compact || words?.tone !== "stopped") && <Arrow className={`relative -top-px ${compact ? "" : "group-hover:hidden"}`} />}
        </span>
      </button>
      {config}
    </div>
  );
}

function Mark({ shown, plain }: { shown: string | undefined; plain: boolean }) {
  if (shown === undefined) return <span />;
  return (
    <span data-rail="" className="relative before:pointer-events-none before:absolute before:-top-px before:bottom-0 before:left-[calc(var(--pick)/2-1px)] before:w-0.5 before:bg-(--set-rail)">
      <span className="absolute inset-y-0 left-0 grid w-(--pick) grid-cols-[minmax(0,1fr)] place-items-center">
        {shown === "" ? (
          <span aria-hidden className="relative -top-px size-3 rounded-full border-2 border-(--set-rail) bg-(--set-card)" />
        ) : (
          <span className="relative -top-px max-w-full border-y-5 border-(--set-card) bg-(--set-card)">
            <span className={`flex h-[30px] min-w-[74px] items-center gap-2 rounded-md px-2.5 text-[13px] font-semibold ${outlined} ${plain ? "text-(--set-text)" : "bg-(--set-accent-wash) text-(--set-accent-text) outline-(--set-accent-line)!"}`}>
              {!plain && <BranchIcon size={14} />}
              <span className="truncate pt-px" title={shown}>
                {shown}
              </span>
            </span>
          </span>
        )}
      </span>
    </span>
  );
}

interface ProjectParts {
  project: Project;
  heading: Ref<HTMLElement>;
  shown: Shown | undefined;
  draft: ProjectsDraft;
  state: PageProps["state"];
  machines: MachineView[];
  logins: string[];
  menu: ReactNode;
  removal: Removal;
  renaming: Renaming;
  file: ConfigRead;
  source: CouncilSource;
}

const overrideCount = ({ savedOf, hasDefault, overridesOf, ownsCouncil, values }: ProjectsDraft, id: string) => {
  const saved = !!savedOf(id);
  const settings = saved ? overridesOf(id, values).length : 0;
  const own = settings + (saved && ownsCouncil(id, values) ? 1 : 0);
  return { own, words: `${counted(own, "override", "overrides")} · ${counted(SETTINGS.filter(hasDefault).length - settings, "inherited setting", "inherited settings")}` };
};

function OpenProject({ small, measured, ...opened }: Omit<ProjectParts, "file" | "source"> & { small: boolean; measured: boolean }) {
  const { project: p } = opened;
  const file = useFactoryConfig(p.id, onGithub(p.repo));
  const parts = { ...opened, file, source: councilSource(file) };
  const section = useRef<HTMLElement>(null);
  useLanding(section, "build-workflow", (hash) => {
    const at = measured ? readProjectPart(hash) : undefined;
    return at?.mark === projectSpot(p.id, "build-workflow") ? at : undefined;
  });
  return (
    <section ref={section} aria-label={small ? undefined : p.name} id={`project-${p.id}`} className={small ? "-mt-[9px] min-w-0" : "col-span-full row-span-2 row-start-1 grid min-w-0 grid-cols-subgrid grid-rows-subgrid"}>
      {small ? <PhoneProject {...parts} /> : <ProjectCard {...parts} />}
      <div className={small ? "" : "col-span-full min-w-0"}>
        {!small && <ProjectLinks project={p} />}
        <ProjectSections {...parts} className={small ? "mt-6" : "mt-8"} />
      </div>
    </section>
  );
}

function ProjectCard(parts: ProjectParts) {
  const { project: p, heading, draft, menu, file, source } = parts;
  const { savedOf, resetLock, resetAll } = draft;
  const saved = savedOf(p.id);
  const count = overrideCount(draft, p.id);
  return (
    <div className={`min-w-0 overflow-hidden pb-0.5 @min-[60rem]:col-start-2 @min-[60rem]:rounded-l-none ${card}`}>
      <header className="flex h-[103px] items-start gap-3 bg-(--set-raised) pl-6">
        <div className="min-w-0 flex-1 pt-[23px]">
          <h3 ref={heading as Ref<HTMLHeadingElement>} tabIndex={-1} className="flex min-w-0 items-center gap-3.5 text-xl leading-6 font-semibold text-(--set-text) outline-none">
            <ProjectChip id={p.id} projects={parts.state.settings.projects} />
            <span className="ml-[5px] truncate" title={p.name}>
              {p.name}
            </span>
          </h3>
          {saved && <p className="mt-[13px] truncate text-[13px] leading-4 font-medium text-(--set-muted)">{count.words}</p>}
        </div>
        <div className="mt-[34px] mr-3 flex shrink-0 items-center">
          <button type="button" disabled={count.own === 0 || !!resetLock(p, source)} onClick={() => resetAll(p, source)} className={`${plainButton} w-[182px]`}>
            <span className="pt-0.5">Reset all to defaults</span>
            <ResetIcon14 className="text-(--set-muted)" />
          </button>
          {menu}
        </div>
      </header>
      <Notices {...parts} className="border-t border-(--set-border) px-6 pb-4" />
      {saved ? (
        <table className="w-full table-fixed border-collapse text-left">
          <colgroup>
            <col />
            <col className="w-[152px]" />
            <col className="w-[158px]" />
            <col className="w-[172px]" />
          </colgroup>
          <thead className="text-xs font-semibold text-(--set-muted)">
            <tr className="h-[54px]">
              <th scope="col" className="pt-0.5 pl-[23px] font-semibold">
                Setting
              </th>
              <th scope="col" className="pt-0.5 font-semibold">All projects</th>
              <th scope="col" title={p.name} className="truncate pt-0.5 font-semibold text-(--set-text)">
                {p.name}
              </th>
              <td />
            </tr>
          </thead>
          {SETTINGS.map((setting) => (
            <SettingRow key={setting} {...parts} saved={saved} setting={setting} />
          ))}
          <CouncilRow key={p.id} project={p} draft={draft} file={file} source={source} />
          <tbody>
            <BuilderRow {...parts} />
          </tbody>
        </table>
      ) : (
        <p className="border-t border-(--set-border) px-6 py-4 text-xs text-(--set-dim)">The factory setting shows once the daemon&apos;s settings arrive.</p>
      )}
    </div>
  );
}

function ProjectLinks({ project: p }: { project: Project }) {
  return (
    <>
      <p className="mt-[21px] flex gap-[9px] text-[13px] leading-[18px] font-medium text-(--set-muted)">
        <InfoIcon size={16} className="mt-px" />
        <span className="min-w-0 break-words">{`Overrides apply only to ${p.name}. Choose Use default to follow future changes to All projects.`}</span>
      </p>
      <div className="mt-6 flex flex-wrap items-center gap-x-[35px] [&>a:not(:last-child)]:mt-1 gap-y-3">
        <PageLink category="credentials">GitHub logins</PageLink>
        <PageLink category="factory">Factory settings</PageLink>
        <Link to="/settings/projects/$project/workflow" params={{ project: p.id }} className={`${linkButton} ml-auto w-48 gap-2! leading-[inherit]! text-(--set-text) ${focusRing}`}>
          <span className="pt-0.5">
            Workflow<span aria-hidden="true"> →</span>
          </span>
        </Link>
      </div>
    </>
  );
}

function PhoneProject(parts: ProjectParts) {
  const { project: p, heading, draft, state, machines, logins, shown, file, source } = parts;
  const { savedOf, resetLock, resetAll, now } = draft;
  const saved = savedOf(p.id);
  const count = overrideCount(draft, p.id);
  const group = (title: string, settings: readonly Setting[], more?: ReactNode) => (
    <>
      <PhoneHeading>{title}</PhoneHeading>
      <div className={`mt-3.5 overflow-hidden ${card}`}>
        {settings.map((setting) => (
          <PhoneSetting key={setting} project={p} setting={setting} draft={draft} logins={logins} notes={saved && <SettingNotes {...parts} saved={saved} setting={setting} factoryOn={claimsWork(saved, now, p.id)} status={shown?.status ?? state.factory?.[p.id]} />} />
        ))}
        {more}
      </div>
    </>
  );
  return (
    <>
      {saved && (
        <p ref={heading as Ref<HTMLParagraphElement>} tabIndex={-1} className="pl-0.5 text-sm text-(--set-muted) outline-none">
          {count.words}
        </p>
      )}
      <Notices {...parts} className="mt-1" />
      {saved ? (
        <>
          {group("GitHub login", ["login"])}
          {group(
            "Factory runs",
            COLUMNS,
            <>
              <CouncilRow key={p.id} project={p} draft={draft} file={file} source={source} phone />
              <PhoneBuilder project={p} draft={draft} state={state} machines={machines} />
            </>,
          )}
          <button type="button" disabled={count.own === 0 || !!resetLock(p, source)} onClick={() => resetAll(p, source)} className={phoneButton}>
            Reset all to defaults
          </button>
        </>
      ) : (
        <p className="mt-4 text-xs text-(--set-dim)">The factory setting shows once the daemon&apos;s settings arrive.</p>
      )}
      <PhoneHeading className="mt-6">Project settings</PhoneHeading>
      <PhoneLinks workflow={p.id} links={[["credentials", "GitHub logins"], ["factory", "Factory defaults"]]} className="mt-3.5" />
    </>
  );
}

function Notices({ project: p, shown, draft, machines, removal, renaming, className }: ProjectParts & { className: string }) {
  const { refused, nameOf, savedOf, followLock } = draft;
  const note = refused[p.id];
  const problems = problemsOf(shown);
  const locks = savedOf(p.id) ? [...new Set(SETTINGS.map((setting) => followLock(setting)))] : [];
  return (
    <div className={`${className} empty:hidden`}>
      {problems.map((problem) => (
        <div key={problem.key} className="mt-4">
          <p className="text-[13px] text-(--set-err)">{problem.line}</p>
          <TodoLine todo={problem.todo} name={nameOf} known={(machineId) => machines.some((m) => m.id === machineId && m.listed)} />
        </div>
      ))}
      {locks.map((reason) => (
        <LockedReason key={reason ?? ""} reason={reason} className="mt-3" />
      ))}
      <RemoveRefusal project={p} removal={removal} />
      <RenameRefusal project={p} renaming={renaming} />
      {note && note.key === undefined && !note.vimsLogin && (
        <p role="alert" className="mt-2 text-xs text-(--set-err)">
          {note.message}
        </p>
      )}
    </div>
  );
}

function SettingNotes({ project: p, saved, factoryOn, status, setting, draft, state, machines, logins }: ProjectParts & { saved: ProjectFactory; factoryOn: boolean; status: FactoryStatus | undefined; setting: Setting }) {
  const { inherited, keys } = settingOn(draft, p.id, setting);
  return (
    <>
      {setting === "login" && factoryOn && <ActsAsLine repo={p.repo} status={status} />}
      {setting === "login" && saved.on && saved.logins.map((login) => <CoverageLine key={login} login={login} state={state} machines={machines} />)}
      {setting === "login" && !inherited && <LoginHint logins={logins} current={draft.valueOf(p.id, setting)} machines={machines} />}
      <ProjectNote projectId={p.id} keys={keys} draft={draft} />
    </>
  );
}

const overriddenWash = (overridden: boolean) => (overridden ? "bg-(--set-accent-wash)" : "");

function DefaultRow({ ref, label, help, wide = false, byDefault, inherited, overridden, action, locked, onOverride, onDefault, mark, status, value, notes, children }: DefaultRowProps & { help: string; wide?: boolean; overridden: boolean; children?: ReactNode }) {
  return (
    <tbody ref={ref as Ref<HTMLTableSectionElement>} tabIndex={ref && -1} {...mark.attributes} className={`${focusRing} -outline-offset-2`}>
      <tr className={`h-[93px] border-t border-t-(--set-border) ${overriddenWash(overridden)} ${mark.className}`}>
        <td className="py-3.5 pr-4 pl-[22px] align-top">
          {status}
          <p className="text-base leading-5 font-semibold text-(--set-text)">{label}</p>
          <p className="mt-2 max-w-[194px] text-[13px] leading-[18px] font-medium text-(--set-muted)">{help}</p>
          {notes}
        </td>
        <td className="relative pr-[15px] pb-px">
          <span title={byDefault} className={`block truncate font-medium ${wide ? "w-[88px] text-[13px]" : "w-[66px] text-sm"} ${inherited ? "text-(--set-text)" : "text-(--set-muted)"}`}>
            {byDefault}
          </span>
          <span aria-hidden className={`absolute top-1/2 -mt-[0.5px] h-px bg-(--set-border) ${wide ? `left-[91px] ${overridden ? "w-[13px]" : "w-11"}` : `left-[63px] ${overridden ? "w-[22px]" : "w-[74px]"}`}`} />
          {overridden && <span aria-hidden className={`absolute top-1/2 -mt-[0.5px] h-px bg-(--set-accent-text) ${wide ? "left-[122px] w-[13px]" : "left-[115px] w-[22px]"}`} />}
          {inherited ? (
            <InheritIcon className={`absolute top-1/2 -mt-[0.5px] -translate-y-1/2 text-(--set-rail) ${wide ? "left-[102px]" : "left-[90px]"}`} />
          ) : (
            overridden && <BranchIcon className="absolute top-1/2 -mt-[0.5px] left-[90px] -translate-y-1/2 text-(--set-accent-text)" />
          )}
          <ChevronRightIcon size={15} className={`absolute top-[calc(50%-8px)] right-[5px] ${overridden ? "text-(--set-accent-text)" : "text-(--set-muted)"}`} />
        </td>
        <td className={inherited ? "pr-4 pb-[3px]" : "pr-4 pb-px"}>{inherited ? <span className="text-[13px] font-medium text-(--set-muted)">Inherited</span> : value}</td>
        <td className="pr-6 pb-px">
          {action === "override" && (
            <button type="button" disabled={locked} aria-label={`Override ${label}`} onClick={onOverride} className={`${plainButton} w-full pt-[1.5px] pr-[5px]! [&>svg]:-mt-[1.5px]`}>
              Override
              <BranchIcon size={14} className="text-(--set-muted)" />
            </button>
          )}
          {action === "default" && <UseDefault label={label} disabled={locked} onUse={onDefault} className={`${plainButton} w-full pt-[1.5px] pr-[5px]! [&>svg]:-mt-[1.5px]`} icon={<ResetIcon14 className="text-(--set-muted)" />} />}
        </td>
      </tr>
      {children}
    </tbody>
  );
}

function SettingRow({ saved, setting, ...parts }: ProjectParts & { saved: ProjectFactory; setting: Setting }) {
  const { project: p, draft, logins, state, shown } = parts;
  const { now, lockOf, followLock, isChanged, isStale, override, toDefault } = draft;
  const { keys, inherited, overridden, byDefault } = settingOn(draft, p.id, setting);
  const mark = changeMark({ changed: keys.some(isChanged), stale: keys.some(isStale) });
  return (
    <DefaultRow
      label={SETTING_LABEL[setting]}
      help={SETTING_HELP[setting]}
      wide={setting === "login"}
      byDefault={byDefault}
      inherited={inherited}
      overridden={overridden}
      action={inherited ? "override" : "default"}
      locked={inherited ? !!lockOf(setting, false) : !!followLock(setting)}
      onOverride={() => override(p, setting)}
      onDefault={() => toDefault(p, setting)}
      mark={mark}
      value={<OverrideControl project={p} setting={setting} draft={draft} logins={logins} />}
    >
      <tr data-testid={`${setting}-notes`} className={`${overriddenWash(overridden)} has-[div:empty]:hidden ${mark.className}`}>
        <td colSpan={4} className="p-0">
          <div className="px-6 pb-3">
            <SettingNotes {...parts} saved={saved} setting={setting} factoryOn={claimsWork(saved, now, p.id)} status={shown?.status ?? state.factory?.[p.id]} />
          </div>
        </td>
      </tr>
    </DefaultRow>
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

function CouncilRow({ project: p, draft, file, source, phone = false }: Pick<ProjectParts, "project" | "draft" | "file" | "source"> & { phone?: boolean }) {
  const { values, set, councilLock, councilDefault, ownsCouncil, markOf } = draft;
  const unknown = source === "unread";
  const row = useRef<HTMLElement>(null);
  const [retried, setRetried] = useState(false);
  const readAgain = retried && !unknown;
  useEffect(() => {
    if (readAgain && document.activeElement === document.body) row.current?.focus({ preventScroll: true });
  }, [readAgain]);
  const key = keyCouncil(p.id);
  const own = String(values[key]);
  const fromFile = source === "file" ? file.data?.review : undefined;
  const saved = ownsCouncil(p.id, values);
  const overridden = !fromFile && saved;
  const locked = !!councilLock || unknown;
  const options = COUNCIL_GATES.some((o) => o.value === own) ? COUNCIL_GATES : [...COUNCIL_GATES, { value: own, label: councilGateLabel(own) }];
  const start = COUNCIL_GATES.some((o) => o.value === councilDefault) ? councilDefault : "advises";
  const unread = unknown && <UnreadConfig file={file} onRetry={() => setRetried(true)} />;
  const shared: DefaultRowProps = {
    ref: row,
    label: COUNCIL_LABEL,
    byDefault: councilGateLabel(councilDefault),
    inherited: !fromFile && !overridden && !unknown,
    action: saved ? "default" : fromFile ? "none" : "override",
    locked,
    onOverride: () => set(p.id, key, start),
    onDefault: () => {
      set(p.id, key, "");
      if (fromFile) row.current?.focus({ preventScroll: true });
    },
    mark: markOf(key),
    status: (
      <p role="status" className="sr-only">
        {readAgain && (source === "file" ? "Foundry read .dw/config.yml. It sets this." : "Foundry read .dw/config.yml. It does not set this.")}
      </p>
    ),
    value: (
      <>
        {fromFile && <p className={phone ? "pt-[14px] text-right text-sm leading-4 text-(--set-text)" : "text-sm font-medium text-(--set-text)"}>{FILE_REVIEW[fromFile]}</p>}
        {fromFile && <p className={`mt-1 text-[12.5px] leading-4 text-(--set-muted) ${phone ? "text-right" : ""}`}>Set in .dw/config.yml</p>}
        {overridden && <SettingSelect member={phone ? "quiet" : "project"} aria-label={`${COUNCIL_LABEL} for ${p.name}`} tone="override" value={own} disabled={locked} onChange={(e) => set(p.id, key, e.target.value)} options={options} />}
        {!phone && unread}
      </>
    ),
    notes: (
      <>
        {phone && unread}
        {!fromFile && file.data?.review === "off" && <p className="mt-1 text-[13px] text-(--set-muted)">This project has no review.</p>}
        {fromFile && saved && <p className="mt-1 text-[13px] text-(--set-muted)">{`The ${councilGateLabel(own)} saved here is not used. Use default clears it.`}</p>}
        {(!fromFile || saved) && <LockedReason reason={councilLock} />}
        <ProjectNote projectId={p.id} keys={[key]} draft={draft} />
      </>
    ),
  };
  return phone ? <PhoneDefaultRow {...shared} /> : <DefaultRow {...shared} help={COUNCIL_HELP} overridden={overridden} />;
}

type BuilderParts = Pick<ProjectParts, "project" | "draft" | "state" | "machines">;

function BuilderRow(parts: BuilderParts) {
  const { project: p, draft } = parts;
  const key = keyBuilder(p.id);
  const mark = draft.markOf(key);
  return (
    <tr {...mark.attributes} className={`border-t border-t-(--set-border) ${draft.values[key] === "" ? "" : "bg-(--set-accent-wash)"} ${mark.className}`}>
      <td className="py-3.5 pr-4 pl-[23px] align-top">
        <p className="text-base leading-5 font-semibold text-(--set-text)">{BUILDER_LABEL}</p>
        <p className="mt-2 text-[13px] leading-[18px] font-medium text-(--set-muted)">{BUILDER_HELP}</p>
        <LockedReason reason={draft.builderLock} />
        <ProjectNote projectId={p.id} keys={[key]} draft={draft} />
      </td>
      <td className="pr-3 text-[13px] font-medium text-(--set-muted)">Set per project</td>
      <td colSpan={2} data-land={projectSpot(p.id, "build-workflow")} className="py-3.5 pr-6">
        <BuilderControl {...parts} />
      </td>
    </tr>
  );
}

function PhoneBuilder(parts: BuilderParts) {
  const { project: p, draft } = parts;
  const key = keyBuilder(p.id);
  const mark = draft.markOf(key);
  return (
    <div {...mark.attributes} className={`relative pr-[15px] pl-[13px] py-3 before:left-[15px] ${phoneLined} ${mark.className}`}>
      <p className="text-[15px] text-(--set-text)">{BUILDER_LABEL}</p>
      <p className="mt-0.5 mb-2.5 text-[12.5px] text-(--set-muted)">{BUILDER_HELP}</p>
      <div data-land={projectSpot(p.id, "build-workflow")}>
        <BuilderControl {...parts} phone />
      </div>
      <LockedReason reason={draft.builderLock} />
      <ProjectNote projectId={p.id} keys={[key]} draft={draft} />
    </div>
  );
}

function BuilderControl({ project: p, draft, state, machines, phone = false }: BuilderParts & { phone?: boolean }) {
  const { now, values, set, builderLock } = draft;
  const key = keyBuilder(p.id);
  const builder = String(values[key]);
  const allowed = splitIds(values[keyMachines(p.id)]);
  const lacking = machinesWithoutBuilder(machines, allowed, state.held, builder);
  const gateless = builder === "" ? [] : machinesWithoutBuilder(machines, allowed, state.held, "");
  const choices = builderChoices(machines, allowed, state.held, [String(now[key]), builder]);
  return (
    <>
      <SettingSelect member={phone ? "phone" : "project"} aria-label={`${BUILDER_LABEL} for ${p.name}`} tone={builder === "" ? "plain" : "override"} value={builder} disabled={!!builderLock} onChange={(e) => set(p.id, key, e.target.value)} options={choices} />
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
    </>
  );
}

function ProjectSections({ project: p, draft, state, machines, className }: ProjectParts & { className: string }) {
  const id = useId();
  const status = state.factory?.[p.id];
  const { factoryAccess, factoryReason, nameOf, hostOf, savedOf, now, values, set, isChanged, isStale } = draft;
  const saved = savedOf(p.id);
  const savedHost = hostOf(p.id);
  const noteFor = (...keys: string[]) => <ProjectNote projectId={p.id} keys={keys} draft={draft} />;
  return (
    <div data-testid="project-sections" className={`@container space-y-4 text-sm [&>*]:overflow-hidden [&>*]:rounded-xl [&>*]:bg-(--set-card) [&>*]:outline-1 [&>*]:outline-offset-[-0.5px] [&>*]:outline-(--set-border) [&>*]:outline-solid [&>*>*]:border-y-0! ${className}`}>
      <div>
        <table aria-label={`Runs for ${p.name}`} className="w-full table-fixed border-collapse text-left text-sm">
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
      </div>
      {saved && (
        <div className="px-3 pb-1">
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
        <div className="px-3 pb-1">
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
        <div className="px-3 pb-1">
          <FactoryConfigBlock project={p} own={saved} fleet={state.settings.factory ?? FACTORY_DEFAULTS} />
        </div>
      )}
    </div>
  );
}

function ProjectMenu({ project: p, removal, renaming, open, setOpen }: { project: Project; removal: Removal; renaming: Renaming; open: boolean; setOpen: (open: boolean) => void }) {
  return (
    <Popover.Root
      modal={false}
      open={open}
      onOpenChange={(opened) => {
        setOpen(opened);
        if (!opened) return;
        removal.setConfirming(null);
        renaming.setRenaming(null);
      }}
    >
      <Popover.Trigger aria-label={`More for ${p.name}`} className="grid size-[34px] shrink-0 place-items-center rounded-lg text-(--set-text) hover:bg-(--set-raised) hover:text-(--set-text)">
        <MoreIcon18 />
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
                  renaming.setName(p.name);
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
