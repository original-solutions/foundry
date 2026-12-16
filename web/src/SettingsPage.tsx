import { Link, useParams } from "@tanstack/react-router";
import { useEffect, useRef } from "react";
import { useFactoryOverview } from "./factory";
import { useLanding } from "./landing";
import { SettingsAccounts } from "./SettingsAccounts";
import { SettingsAppearance } from "./SettingsAppearance";
import { SettingsFactory } from "./SettingsFactory";
import { SettingsIntegrations } from "./SettingsIntegrations";
import { SettingsKeyboard } from "./SettingsKeyboard";
import { SettingsMachine } from "./SettingsMachine";
import { SettingsMachines } from "./SettingsMachines";
import { SettingsNotifications } from "./SettingsNotifications";
import { SettingsProjects } from "./SettingsProjects";
import { SettingsSchedules } from "./SettingsSchedules";
import type { PageProps } from "./SettingsRow";
import { SettingsSkills } from "./SettingsSkills";
import { categoryOf, navEntries, type Category, type NavEntry } from "./settingsNav";
import { spotOn } from "./settingSpots";
import { useTheme } from "./theme";

const nowhere = () => undefined;

const testIds: Partial<Record<Category, string>> = { accounts: "ai-accounts-nav-item" };

const chipTone = { offline: "border-red-400/40 text-red-300", "update ready": "border-sky-400/40 text-sky-300", coordinator: "border-emerald-400/40 text-emerald-300" };

function Entry({ entry, active, machine, integration }: { entry: NavEntry; active: boolean; machine: string | undefined; integration: string | undefined }) {
  const deeper = machine !== undefined || integration !== undefined;
  return (
    <div className="shrink-0">
      <Link
        to="/settings/$category"
        params={{ category: entry.category }}
        activeOptions={{ exact: true }}
        aria-current={active && !deeper ? "page" : undefined}
        data-open={active || undefined}
        data-testid={testIds[entry.category]}
        className={`flex flex-col items-start gap-0.5 rounded-md px-2.5 py-2 font-flow leading-[normal] whitespace-nowrap ${active && !deeper ? "bg-(--set-raised)" : `hover:bg-(--set-raised)${active ? " max-[719px]:bg-(--set-raised)" : ""}`}`}
      >
        <span className={`w-full text-[13px] ${active && !deeper ? "font-semibold text-(--set-text)" : "font-medium text-(--set-muted)"}`}>{entry.label}</span>
        {entry.summary && (
          <span title={entry.summary} className="hidden w-full truncate text-[11px] text-(--set-dim) min-[720px]:block">
            {entry.summary}
          </span>
        )}
      </Link>
      {entry.machines && entry.machines.length > 0 && (
        <ul className="mt-0.5 ml-3 hidden border-l border-(--set-border) min-[720px]:block">
          {entry.machines.map((m) => (
            <li key={m.id}>
              <Link
                to="/settings/machines/$machine"
                params={{ machine: m.id }}
                aria-current={machine === m.id ? "page" : undefined}
                className={`flex items-baseline justify-between gap-2 rounded-md px-2.5 py-1 text-xs ${machine === m.id ? "bg-(--set-raised) text-(--set-text)" : "text-(--set-muted) hover:bg-(--set-raised)"}`}
              >
                <span title={m.name} className="min-w-0 truncate">
                  {m.name}
                </span>
                {m.chip && <span className={`shrink-0 rounded-full border px-1.5 text-[10px] leading-[14px] ${chipTone[m.chip]}`}>{m.chip}</span>}
              </Link>
            </li>
          ))}
        </ul>
      )}
      {entry.integrations && entry.integrations.length > 0 && (
        <ul className="mt-0.5 ml-3 hidden border-l border-(--set-border) min-[720px]:block">
          {entry.integrations.map((i) => (
            <li key={i.id}>
              <Link
                to="/settings/integrations/$integration"
                params={{ integration: i.id }}
                aria-current={integration === i.id ? "page" : undefined}
                className={`block rounded-md px-2.5 py-1 text-xs ${integration === i.id ? "bg-(--set-raised) text-(--set-text)" : "text-(--set-muted) hover:bg-(--set-raised)"}`}
              >
                <span className="block truncate">{i.name}</span>
                <span title={i.summary} className="block truncate text-[11px] text-(--set-dim)">
                  {i.summary}
                </span>
              </Link>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function SettingsPage({ notify, machines, here, state, onSchedule }: PageProps) {
  const { category: named, machine, integration } = useParams({ strict: false });
  const category: Category = machine !== undefined ? "machines" : integration !== undefined ? "integrations" : categoryOf(named);
  const theme = useTheme();
  const { data: overview } = useFactoryOverview(state.factory, state.settings.seq);

  const groups = navEntries({
    factory: overview?.settings,
    projects: state.settings.projects,
    projectFactory: state.settings.project_factory ?? {},
    machines,
    host: state.settings.host,
    schedules: state.settings.schedules,
    skills: state.settings.skills,
    lessons: state.settings.lessons,
    accounts: state.accounts,
    accountSettings: state.settings.accounts,
    notify: { ...notify.notify, desktop: notify.notify.desktop && notify.desktop === "allowed" },
    theme,
  });
  const props: PageProps = { state, machines, here, notify, onSchedule };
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
      <nav
        ref={nav}
        aria-label="Settings"
        className="flex shrink-0 gap-1 overflow-x-auto border-b border-(--set-border) p-2 min-[720px]:mr-[-0.5px] min-[720px]:box-content min-[720px]:w-[259.5px] min-[720px]:flex-col min-[720px]:gap-0.5 min-[720px]:overflow-x-visible min-[720px]:overflow-y-auto min-[720px]:border-r min-[720px]:border-b-0 min-[720px]:px-3 min-[720px]:py-5"
      >
        <div aria-hidden="true" className="hidden h-0.5 w-px shrink-0 min-[720px]:block" />
        {groups.map((group, at) => (
          <div key={group.title} className={`flex gap-1 min-[720px]:flex-col min-[720px]:gap-0.5 ${at > 0 ? "min-[720px]:mt-4" : ""}`}>
            <p className="hidden px-2.5 pt-1.5 pb-1 font-flow-mono text-[10px] leading-[normal] tracking-[1.5px] whitespace-nowrap text-(--set-dim) uppercase min-[720px]:block">{group.title}</p>
            {group.entries.map((entry) => (
              <Entry key={entry.category} entry={entry} active={entry.category === category} machine={entry.category === "machines" ? machine : undefined} integration={entry.category === "integrations" ? integration : undefined} />
            ))}
          </div>
        ))}
      </nav>
      <div ref={content} className="min-h-0 min-w-0 flex-1 overflow-y-auto">
        {category === "accounts" ? (
          <SettingsAccounts {...props} />
        ) : (
          <div className="max-w-[1208px] px-10 py-7 font-flow max-md:px-4 max-md:py-5">
            <PageFor category={category} machine={machine} integration={integration} props={props} />
          </div>
        )}
      </div>
    </div>
  );
}

function PageFor({ category, machine, integration, props }: { category: Category; machine: string | undefined; integration: string | undefined; props: PageProps }) {
  switch (category) {
    case "factory":
      return <SettingsFactory {...props} />;
    case "projects":
      return <SettingsProjects {...props} />;
    case "schedules":
      return <SettingsSchedules {...props} />;
    case "skills":
      return <SettingsSkills {...props} />;
    case "machines":
      return machine !== undefined ? <SettingsMachine {...props} machineId={machine} /> : <SettingsMachines {...props} />;
    case "accounts":
      return null;
    case "integrations":
      return <SettingsIntegrations {...props} integration={integration} />;
    case "notifications":
      return <SettingsNotifications {...props} />;
    case "appearance":
      return <SettingsAppearance {...props} />;
    case "keyboard":
      return <SettingsKeyboard {...props} />;
  }
}
