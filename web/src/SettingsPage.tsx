import { useQuery } from "@tanstack/react-query";
import { useLocation, useParams } from "@tanstack/react-router";
import { useEffect, useRef } from "react";
import { AccountEdits } from "./accountParts";
import { antigravityInUse } from "./accounts";
import type { Project } from "./api";
import { useFactoryOverview } from "./factory";
import { readFactory, stoppedCount, todoCount } from "./factoryReadout";
import { projectSpot, readProject, useLanding } from "./landing";
import { pollEvery } from "./poll";
import { ProjectWorkflow } from "./ProjectWorkflow";
import { useReviewGate } from "./reviewGateApi";
import { listSchedules, nextOf, schedulesKey } from "./scheduleApi";
import { SettingsAccounts } from "./SettingsAccounts";
import { SettingsAccountAccess } from "./SettingsAccountAccess";
import { SettingsAway } from "./SettingsAway";
import { SettingsBrowser } from "./SettingsBrowser";
import { SettingsCouncil } from "./SettingsCouncil";
import { SettingsReviewGate } from "./SettingsReviewGate";
import { SettingsCouncilGate } from "./SettingsCouncilGate";
import { SettingsCredentials } from "./SettingsCredentials";
import { SettingsDirector } from "./SettingsDirector";
import { SettingsFactory } from "./SettingsFactory";
import { integrationOf } from "./integrations";
import { SettingsIntegrations } from "./SettingsIntegrations";
import { SettingsLabs } from "./SettingsLabs";
import { SettingsMachine } from "./SettingsMachine";
import { SettingsMachines } from "./SettingsMachines";
import { SettingsProjects } from "./SettingsProjects";
import { SettingsSchedules } from "./SettingsSchedules";
import type { PageProps } from "./SettingsRow";
import { SettingsSkills } from "./SettingsSkills";
import { NavGroups, SettingsBack, type Parent } from "./SettingsMap";
import { categoryOf, navEntries, type Category } from "./settingsNav";
import { spotOn } from "./settingSpots";
import { useNow } from "./StepsPanel";
import { useThemeChoice } from "./theme";

const nowhere = () => undefined;
const SCHEDULES_EVERY = 60_000;

function parentOf({ category, machine, watching, access, workflow, open }: { category: Category; machine: string | undefined; watching: boolean; access: boolean; workflow: boolean; open: Project | undefined }): Parent | undefined {
  const to = (label: string, hash?: string): Parent => ({ label, to: "/settings/$category", params: { category }, hash });
  if (watching) return to("This browser");
  if (access) return to("AI accounts");
  if (machine !== undefined) return to("All machines");
  if (workflow && open) return to(open.name, projectSpot(open.id));
  return workflow || open ? to("All projects") : undefined;
}

export function SettingsPage({ notify, machines, here, state, onSchedule, onKeys }: PageProps) {
  const { category: named, machine, integration, project } = useParams({ strict: false });
  const access = useLocation({ select: (l) => l.pathname === "/settings/accounts/access" });
  const category: Category = access ? "accounts" : machine !== undefined ? "machines" : integration !== undefined ? (integrationOf(integration)?.id ?? "vims") : project !== undefined ? "projects" : categoryOf(named);
  const watching = category === "browser" && named === "watching";
  const spot = readProject(useLocation({ select: (l) => l.hash }))?.mark;
  const open = category === "projects" ? state.settings.projects.find((p) => (project === undefined ? projectSpot(p.id) === spot : p.id === project)) : undefined;
  const theme = useThemeChoice();
  const { data: overview } = useFactoryOverview(state.factory, state.settings.seq);
  const read = readFactory(overview, state.factory, state.settings, (id) => id);
  const scheduled = Object.keys(state.settings.schedules ?? {}).length > 0;
  const { data: listed } = useQuery({
    queryKey: [...schedulesKey, state.settings.seq],
    queryFn: listSchedules,
    enabled: scheduled,
    retry: false,
    placeholderData: (previous) => previous,
    refetchInterval: pollEvery(SCHEDULES_EVERY, scheduled),
  });
  const { view: reviewGate } = useReviewGate(state.settings.seq);
  const now = useNow(SCHEDULES_EVERY);

  const groups = navEntries({
    factory: overview?.settings,
    director: state.settings.director,
    council: state.settings.council,
    reviewGate,
    projects: state.settings.projects,
    machines,
    host: state.settings.host,
    schedules: state.settings.schedules,
    held: state.held,
    lessons: state.settings.lessons,
    accounts: state.accounts,
    accountSettings: state.settings.accounts,
    notify: { ...notify.notify, desktop: notify.notify.desktop && notify.desktop === "allowed" },
    theme,
    factoryTodo: todoCount(read),
    stopped: stoppedCount(read),
    antigravity: antigravityInUse(state, here, machines),
    nextRun: scheduled ? nextOf(listed) : undefined,
    now,
    away: state.settings.away,
  });
  const props: PageProps = { state, machines, here, notify, onSchedule, onKeys };
  const where = { category, deeper: integration !== undefined && !integrationOf(integration) };
  const nav = useRef<HTMLElement>(null);
  const content = useRef<HTMLDivElement>(null);
  useLanding(content, "browser", category === "browser" && !watching ? spotOn("browser") : nowhere);
  useEffect(() => {
    nav.current?.querySelector("[data-open]")?.scrollIntoView?.({ block: "nearest" });
  }, [category]);

  return (
    <div className="flex h-full flex-col bg-(--set-bg) min-[720px]:flex-row">
      <nav
        ref={nav}
        aria-label="Settings"
        className="mr-[-0.5px] flex w-[260.5px] shrink-0 flex-col gap-0.5 overflow-y-auto border-r border-(--set-border) bg-(--set-menu) px-3 pt-6 pb-5 max-[719px]:hidden"
      >
        <NavGroups groups={groups} where={where} />
      </nav>
      <SettingsBack groups={groups} where={where} parent={parentOf({ category, machine, watching, access, workflow: project !== undefined, open })} />
      <div ref={content} data-testid="settings-content" className="relative min-h-0 min-w-0 flex-1 overflow-y-auto">
        <AccountEdits settings={props.state.settings} open={category === "accounts"}>
          {category === "accounts" ? (
            access ? (
              <SettingsAccountAccess {...props} />
            ) : (
              <SettingsAccounts {...props} />
            )
          ) : (
            <div className={`${category === "factory" || category === "projects" || category === "machines" ? "" : "max-w-[1208px]"} px-10 py-7 font-flow max-md:px-4 max-md:py-5`}>
              <PageFor category={category} machine={machine} integration={integration} project={project} watching={watching} props={props} />
            </div>
          )}
        </AccountEdits>
      </div>
    </div>
  );
}

function PageFor({ category, machine, integration, project, watching, props }: { category: Category; machine: string | undefined; integration: string | undefined; project: string | undefined; watching: boolean; props: PageProps }) {
  switch (category) {
    case "factory":
      return <SettingsFactory {...props} />;
    case "director":
      return <SettingsDirector {...props} />;
    case "council":
      return <SettingsCouncil {...props} />;
    case "review-gate":
      return <SettingsReviewGate {...props} />;
    case "council-gate":
      return <SettingsCouncilGate {...props} />;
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
    case "vims":
      return <SettingsIntegrations {...props} integration={integration ?? category} />;
    case "browser":
      return watching ? <SettingsAway {...props} holds={(id) => props.state.held[id]?.notify_webhook} /> : <SettingsBrowser {...props} />;
    case "labs":
      return <SettingsLabs {...props} />;
  }
}
