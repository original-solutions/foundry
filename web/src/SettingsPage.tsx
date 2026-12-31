import { useParams } from "@tanstack/react-router";
import { useEffect, useRef } from "react";
import { useFactoryOverview } from "./factory";
import { readFactory, todoCount } from "./factoryReadout";
import { useLanding } from "./landing";
import { ProjectWorkflow } from "./ProjectWorkflow";
import { SettingsAccounts } from "./SettingsAccounts";
import { SettingsAppearance } from "./SettingsAppearance";
import { SettingsCouncil } from "./SettingsCouncil";
import { SettingsCredentials } from "./SettingsCredentials";
import { SettingsDirector } from "./SettingsDirector";
import { SettingsFactory } from "./SettingsFactory";
import { integrationOf } from "./integrations";
import { SettingsIntegrations } from "./SettingsIntegrations";
import { SettingsKeyboard } from "./SettingsKeyboard";
import { SettingsLabs } from "./SettingsLabs";
import { SettingsMachine } from "./SettingsMachine";
import { SettingsMachines } from "./SettingsMachines";
import { SettingsNotifications } from "./SettingsNotifications";
import { SettingsPlugins } from "./SettingsPlugins";
import { SettingsProjects } from "./SettingsProjects";
import { SettingsSchedules } from "./SettingsSchedules";
import type { PageProps } from "./SettingsRow";
import { SettingsSkills } from "./SettingsSkills";
import { AllSettings, NavGroups } from "./SettingsMap";
import { categoryOf, navEntries, type Category } from "./settingsNav";
import { spotOn } from "./settingSpots";
import { useThemeChoice } from "./theme";

const nowhere = () => undefined;

export function SettingsPage({ notify, machines, here, state, onSchedule }: PageProps) {
  const { category: named, machine, integration, project } = useParams({ strict: false });
  const category: Category = machine !== undefined ? "machines" : integration !== undefined ? (integrationOf(integration)?.id ?? "plugins") : project !== undefined ? "projects" : categoryOf(named);
  const theme = useThemeChoice();
  const { data: overview } = useFactoryOverview(state.factory, state.settings.seq);

  const groups = navEntries({
    factory: overview?.settings,
    director: state.settings.director,
    council: state.settings.council,
    projects: state.settings.projects,
    projectFactory: state.settings.project_factory ?? {},
    machines,
    host: state.settings.host,
    schedules: state.settings.schedules,
    held: state.held,
    lessons: state.settings.lessons,
    accounts: state.accounts,
    accountSettings: state.settings.accounts,
    notify: { ...notify.notify, desktop: notify.notify.desktop && notify.desktop === "allowed" },
    away: state.settings.away,
    theme,
    factoryTodo: todoCount(readFactory(overview, state.factory, state.settings, (id) => id)),
  });
  const props: PageProps = { state, machines, here, notify, onSchedule };
  const where = { category, machine, deeper: machine !== undefined || (category === "plugins" && integration !== undefined) };
  const nav = useRef<HTMLElement>(null);
  const content = useRef<HTMLDivElement>(null);
  useLanding(content, "notifications", category === "notifications" ? spotOn("notifications") : nowhere);
  useEffect(() => {
    nav.current?.querySelector("[data-open]")?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    const open = nav.current?.querySelectorAll('[aria-current="page"]');
    open?.[open.length - 1]?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [category, machine, integration]);

  return (
    <div className="flex h-full flex-col bg-(--set-bg) min-[720px]:flex-row">
      <div className="relative shrink-0 min-[720px]:contents">
        <nav
          ref={nav}
          aria-label="Settings"
          className="flex shrink-0 gap-1 overflow-x-auto border-b border-(--set-border) p-2 max-[719px]:scroll-pr-20 max-[719px]:pr-20 max-[719px]:[scrollbar-width:none] min-[720px]:mr-[-0.5px] min-[720px]:box-content min-[720px]:bg-(--set-menu) min-[720px]:w-[259.5px] min-[720px]:flex-col min-[720px]:gap-0.5 min-[720px]:overflow-x-visible min-[720px]:overflow-y-auto min-[720px]:border-r min-[720px]:border-b-0 min-[720px]:px-3 min-[720px]:py-5"
        >
          <NavGroups groups={groups} where={where} />
        </nav>
        <AllSettings groups={groups} where={where} />
      </div>
      <div ref={content} className="relative min-h-0 min-w-0 flex-1 overflow-y-auto">
        {category === "accounts" ? (
          <SettingsAccounts {...props} />
        ) : (
          <div className={`${category === "factory" || category === "projects" || category === "machines" ? "" : "max-w-[1208px]"} px-10 py-7 font-flow max-md:px-4 max-md:py-5`}>
            <PageFor category={category} machine={machine} integration={integration} project={project} props={props} />
          </div>
        )}
      </div>
    </div>
  );
}

function PageFor({ category, machine, integration, project, props }: { category: Category; machine: string | undefined; integration: string | undefined; project: string | undefined; props: PageProps }) {
  switch (category) {
    case "factory":
      return <SettingsFactory {...props} />;
    case "director":
      return <SettingsDirector {...props} />;
    case "council":
      return <SettingsCouncil {...props} />;
    case "projects":
      return project !== undefined ? <ProjectWorkflow {...props} projectId={project} /> : <SettingsProjects {...props} />;
    case "schedules":
      return <SettingsSchedules {...props} />;
    case "skills":
      return <SettingsSkills {...props} />;
    case "machines":
      return machine !== undefined ? <SettingsMachine {...props} machineId={machine} /> : <SettingsMachines {...props} />;
    case "accounts":
      return null;
    case "credentials":
      return <SettingsCredentials {...props} />;
    case "plugins":
      return integration !== undefined ? <SettingsIntegrations {...props} integration={integration} /> : <SettingsPlugins {...props} />;
    case "vims":
      return <SettingsIntegrations {...props} integration={category} />;
    case "notifications":
      return <SettingsNotifications {...props} />;
    case "appearance":
      return <SettingsAppearance {...props} />;
    case "keyboard":
      return <SettingsKeyboard {...props} />;
    case "labs":
      return <SettingsLabs {...props} />;
  }
}
