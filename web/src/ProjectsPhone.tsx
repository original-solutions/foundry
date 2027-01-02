import { Link } from "@tanstack/react-router";
import type { ReactNode, Ref, RefObject } from "react";
import type { Project } from "./api";
import { focusRing, outlined } from "./AccountDialog";
import { faceOf } from "./face";
import { projectSpot } from "./landing";
import { DefaultControl, OverrideControl } from "./ProjectControls";
import { COLUMNS, COUNCIL_LABEL, councilGateLabel, keyCouncil, type Setting, SETTING_LABEL, SETTINGS } from "./projectFields";
import { counted, phoneStatusLine, settingOn, statusLine, type StatusWords } from "./projectStatus";
import { UseDefault } from "./SettingsFactory";
import { changeMark } from "./SettingsRow";
import type { ProjectsDraft } from "./useProjectsDraft";
import { ChevronRightIcon } from "./workflowIcons";

const card = `overflow-hidden rounded-xl bg-(--set-card) ${outlined}`;
const title = "text-[17px] leading-[22px] text-(--set-text)";
export const phoneLined = "before:absolute before:top-0 before:right-0 before:h-px before:bg-(--set-border) first:before:hidden";

interface ListProps {
  projects: Project[];
  draft: ProjectsDraft;
  counted: boolean;
  logins: string[];
  wordsOf: (p: Project) => StatusWords | undefined;
  configOf: (p: Project) => ReactNode;
  onPick: (projectId: string) => void;
  add: ReactNode;
  notices: ReactNode;
  priority: string;
}

export function PhoneProjects({ projects, draft, counted: known, logins, wordsOf, configOf, onPick, add, notices, priority }: ListProps) {
  const { overridden, overridesOf, ownsCouncil, values } = draft;
  const own = (p: Project) => overridesOf(p.id, values).length > 0 || ownsCouncil(p.id, values);
  const group = (name: string, listed: Project[]) =>
    listed.length > 0 && (
      <>
        <h3 className={`mt-[26px] ${title}`}>{name}</h3>
        <div className={`mt-3 ${card}`}>
          {listed.map((p) => (
            <PhoneRow key={p.id} project={p} draft={draft} words={wordsOf(p)} config={configOf(p)} onPick={() => onPick(p.id)} />
          ))}
        </div>
      </>
    );
  return (
    <div className="-mt-3">
      <div className={`px-[15px] pt-[15px] pb-[18px] ${card} rounded-[13px]`}>
        <p className="text-[13px] leading-4 text-(--set-muted)">{counted(projects.length, "project", "projects")}</p>
        {known && (
          <>
            <p className="mt-2 text-[22px] leading-[27px] text-(--set-text)">{counted(projects.length - overridden, "follows every default", "follow every default")}</p>
            <p className="mt-[7px] text-[13px] leading-4 text-(--set-muted)">{`${counted(overridden, "project has", "projects have")} overrides.`}</p>
          </>
        )}
        <div aria-hidden className="mt-3.5 flex h-1.5 gap-[3px]">
          {projects.map((p) => (
            <span key={p.id} className={`min-w-0 flex-1 rounded-[2px] ${wordsOf(p)?.tone === "busy" ? "bg-(--set-accent)" : "bg-(--set-border)"}`} />
          ))}
        </div>
      </div>
      <div className="mt-[26px] flex items-center justify-between gap-3">
        <h3 className={title}>All projects</h3>
        {add}
      </div>
      <p className="mt-3 mb-[7px] text-[13px] leading-4 text-(--set-muted)">Default GitHub login</p>
      <DefaultControl setting="login" label="Default GitHub login" draft={draft} logins={logins} look="phone" className="w-[calc(100%+2px)]" />
      {notices}
      <div className={`mt-4 ${card}`}>
        {COLUMNS.map((setting) => (
          <div key={setting} className={`relative flex min-h-[54px] items-center gap-3 px-[15px] before:left-[15px] ${phoneLined}`}>
            <span className="shrink-0 text-[15px] text-(--set-text)">{SETTING_LABEL[setting]}</span>
            <div className="ml-auto max-w-[70%] min-w-0 text-right">
              <DefaultControl setting={setting} label={`${SETTING_LABEL[setting]} for all projects`} draft={draft} logins={logins} look="quiet" />
            </div>
          </div>
        ))}
      </div>
      <p className="mt-3 text-xs leading-[17px] text-(--set-dim)">{priority}</p>
      {known ? (
        <>
          {group("Project overrides", projects.filter(own))}
          {group("Using defaults", projects.filter((p) => !own(p)))}
        </>
      ) : (
        group("Projects", projects)
      )}
      <PhoneLinks links={[["director", "Director responses"], ["credentials", "GitHub logins"], ["factory", "Factory settings"]]} className="mt-3" />
    </div>
  );
}

function PhoneRow({ project: p, draft, words, config, onPick }: { project: Project; draft: ProjectsDraft; words: StatusWords | undefined; config: ReactNode; onPick: () => void }) {
  const { savedOf, shownOf, hasDefault, ownsCouncil, values } = draft;
  const saved = savedOf(p.id);
  const council = saved && ownsCouncil(p.id, values) ? `${COUNCIL_LABEL}: ${councilGateLabel(String(values[keyCouncil(p.id)]))}` : "";
  const own = saved ? [...SETTINGS.map((setting) => shownOf(p.id, setting)), council].filter((value) => value !== "") : [];
  const overriding = council !== "" || SETTINGS.some((setting) => hasDefault(setting) && saved && shownOf(p.id, setting) !== "");
  const described = `${p.id}-about`;
  const stopped = words?.tone === "stopped";
  const { letters } = faceOf(p.name, undefined);
  return (
    <div className={`relative before:left-[52px] ${phoneLined}`}>
      <button type="button" aria-label={`Edit ${p.name}`} aria-describedby={`${described}-status ${described}-settings`} data-opens={projectSpot(p.id)} onClick={onPick} className={`flex min-h-[69px] w-full items-center gap-2.5 pr-[13px] pl-3 text-left ${focusRing} -outline-offset-2`}>
        <span aria-hidden className={`grid size-[30px] shrink-0 place-items-center rounded-lg text-[13px] font-semibold ${overriding ? "bg-(--set-accent-wash) text-(--set-accent-text)" : "bg-(--set-raised) text-(--set-muted)"}`}>
          {letters}
        </span>
        <span className="min-w-0 flex-1 pb-1.5">
          <span className="block truncate text-[15px] leading-5 text-(--set-text)" title={p.repo}>
            {p.name}
          </span>
          {words && (
            <span id={`${described}-status`} className={`mt-1 block truncate text-[12.5px] leading-4 ${words.tone === "problem" ? "text-(--set-err)" : "text-(--set-muted)"}`} title={statusLine(words)}>
              {phoneStatusLine(words)}
            </span>
          )}
          {saved && (
            <span id={`${described}-settings`} className="sr-only">
              {SETTINGS.map((setting) => `${SETTING_LABEL[setting]}: ${shownOf(p.id, setting) || "uses default"}`).concat(council || []).join(", ")}
            </span>
          )}
        </span>
        {own.length > 0 && <span className={`max-w-[40%] shrink-0 self-start truncate pt-[13px] leading-4 text-sm ${overriding ? "text-(--set-accent-text)" : "text-(--set-muted)"}`}>{own.join(", ")}</span>}
        {stopped && <span className="shrink-0 self-start pt-[13px] text-sm leading-4 text-(--set-err)">Stopped</span>}
        <ChevronRightIcon className="text-(--set-muted)" />
      </button>
      {config && <div className="pr-3 pb-3 pl-[38px]">{config}</div>}
    </div>
  );
}

type Category = "director" | "credentials" | "factory";

export function PhoneLinks({ links, workflow, className }: { links: [Category, string][]; workflow?: string; className: string }) {
  const row = `relative flex min-h-[54px] items-center justify-between gap-3 px-[15px] text-[15px] text-(--set-text) before:left-[15px] ${phoneLined} ${focusRing} -outline-offset-2`;
  const chevron = <ChevronRightIcon className="text-(--set-muted)" />;
  return (
    <nav aria-label="Related settings" className={`${card} ${className}`}>
      {workflow !== undefined && (
        <Link to="/settings/projects/$project/workflow" params={{ project: workflow }} className={row}>
          Workflow
          {chevron}
        </Link>
      )}
      {links.map(([category, label]) => (
        <Link key={category} to="/settings/$category" params={{ category }} className={row}>
          {label}
          {chevron}
        </Link>
      ))}
    </nav>
  );
}

export interface DefaultRowProps {
  ref?: RefObject<HTMLElement | null>;
  label: string;
  byDefault: string;
  inherited: boolean;
  action: "override" | "default" | "none";
  locked: boolean;
  onOverride: () => void;
  onDefault: () => void;
  mark: ReturnType<typeof changeMark>;
  status?: ReactNode;
  value: ReactNode;
  notes?: ReactNode;
}

export function PhoneSetting({ project: p, setting, draft, logins, notes }: { project: Project; setting: Setting; draft: ProjectsDraft; logins: string[]; notes: ReactNode }) {
  const { lockOf, followLock, isChanged, isStale, override, toDefault } = draft;
  const { keys, inherited, byDefault } = settingOn(draft, p.id, setting);
  return (
    <PhoneDefaultRow
      label={SETTING_LABEL[setting]}
      titled={setting === "login"}
      byDefault={byDefault}
      inherited={inherited}
      action={inherited ? "override" : "default"}
      locked={inherited ? !!lockOf(setting, false) : !!followLock(setting)}
      onOverride={() => override(p, setting)}
      onDefault={() => toDefault(p, setting)}
      mark={changeMark({ changed: keys.some(isChanged), stale: keys.some(isStale) })}
      value={<OverrideControl project={p} setting={setting} draft={draft} logins={logins} look="quiet" />}
      notes={notes}
    />
  );
}

export function PhoneDefaultRow({ ref, label, titled = false, byDefault, inherited, action, locked, onOverride, onDefault, mark, status, value, notes }: DefaultRowProps & { titled?: boolean }) {
  return (
    <div ref={ref as Ref<HTMLDivElement>} tabIndex={ref && -1} {...mark.attributes} className={`relative before:left-[15px] ${phoneLined} ${focusRing} -outline-offset-2 ${mark.className}`}>
      {status}
      <div className="flex min-h-[69px] items-center gap-3 pr-[15px] pl-[13px]">
        <div className="min-w-0 flex-1 pb-1.5">
          <p className="truncate text-[15px] leading-5 text-(--set-text)">{titled && inherited ? byDefault : label}</p>
          <div className="mt-1 flex gap-3 text-[12.5px] leading-4 text-(--set-muted)">
            <span className="min-w-0 truncate" title={byDefault}>
              {!inherited ? `All projects · ${byDefault}` : titled ? "Inherited from All projects" : `${byDefault} · Inherited from All projects`}
            </span>
            {action === "default" && <UseDefault label={label} disabled={locked} onUse={onDefault} className={`-my-2 shrink-0 py-2 font-medium text-(--set-accent-text) disabled:opacity-50 ${focusRing}`} />}
          </div>
        </div>
        {action === "override" ? (
          <button type="button" aria-label={`Override ${label}`} disabled={locked} onClick={onOverride} className={`-mr-0.5 flex shrink-0 items-center gap-1.5 self-stretch text-sm text-(--set-accent-text) disabled:opacity-50 ${focusRing}`}>
            <span className="self-start pt-[13px] leading-4">Override</span>
            <ChevronRightIcon className="text-(--set-muted)" />
          </button>
        ) : (
          <div className="max-w-[45%] min-w-0 shrink-0 self-start -mt-px [&>button]:h-11">{value}</div>
        )}
      </div>
      <div className="px-[13px] pb-3 empty:hidden">{notes}</div>
    </div>
  );
}
