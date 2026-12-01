import { Link, useParams } from "@tanstack/react-router";
import { useEffect, useRef, type ReactNode } from "react";
import type { DesktopStatus } from "./AlertsBell";
import { useFactoryOverview } from "./factory";
import type { FleetState, MachineView } from "./fleet";
import type { Notify } from "./notify";
import { SettingsAppearance } from "./SettingsAppearance";
import { SettingsFactory } from "./SettingsFactory";
import { SettingsIntegrations } from "./SettingsIntegrations";
import { SettingsKeyboard } from "./SettingsKeyboard";
import { SettingsMachine } from "./SettingsMachine";
import { SettingsMachines } from "./SettingsMachines";
import { SettingsNotifications } from "./SettingsNotifications";
import { SettingsProjects } from "./SettingsProjects";
import { SettingsSchedules } from "./SettingsSchedules";
import { categoryOf, navEntries, type Category, type NavEntry } from "./settingsNav";
import { useTheme } from "./theme";

/** What every settings page is given: the fleet, the machines as the board shows them, the machine serving the page, and the notification choices. */
export interface PageProps {
  state: FleetState;
  machines: MachineView[];
  here: string | undefined;
  notify: { notify: Notify; desktop: DesktopStatus; onChoose: (change: Partial<Notify>) => void };
}

/** A page of settings: its title over its rows. */
export function Page({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section aria-label={title}>
      <h2 className="text-lg font-semibold text-neutral-100">{title}</h2>
      <div className="mt-3">{children}</div>
    </section>
  );
}

/**
 * One setting: its label and help on the left, its control on the right. A row being edited is
 * `changed`, marked until saved or discarded; one whose value changed elsewhere since it was edited
 * is `stale`. `note` is what is said under the control, such as a refusal.
 */
export function Row({
  label,
  help,
  htmlFor,
  changed = false,
  stale = false,
  note,
  children,
}: {
  label: string;
  help?: ReactNode;
  htmlFor?: string;
  changed?: boolean;
  stale?: boolean;
  note?: ReactNode;
  children: ReactNode;
}) {
  const mark = stale ? "border-l-amber-400" : changed ? "border-l-sky-400" : "border-l-transparent";
  return (
    <div data-row="" data-changed={changed || undefined} data-stale={stale || undefined} className={`grid gap-x-8 gap-y-2 border-b border-l-2 border-b-neutral-800 py-3.5 pl-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)] ${mark}`}>
      <div className="min-w-0">
        {htmlFor ? (
          <label htmlFor={htmlFor} className="block text-sm font-medium text-neutral-200">
            {label}
          </label>
        ) : (
          <div className="text-sm font-medium text-neutral-200">{label}</div>
        )}
        {help && <p className="mt-0.5 text-xs leading-4 text-neutral-500">{help}</p>}
      </div>
      <div className="min-w-0 self-center">
        {children}
        {note}
      </div>
    </div>
  );
}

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
        className={`block rounded-md px-2.5 py-1.5 text-sm whitespace-nowrap min-[720px]:whitespace-normal ${active && !deeper ? "bg-neutral-800 text-neutral-50" : "text-neutral-300 hover:bg-neutral-900"}`}
      >
        <span className="font-medium">{entry.label}</span>
        {entry.summary && (
          <span title={entry.summary} className="mt-0.5 hidden truncate text-xs font-normal text-neutral-500 min-[720px]:block">
            {entry.summary}
          </span>
        )}
      </Link>
      {entry.machines && entry.machines.length > 0 && (
        <ul className="mt-0.5 ml-3 hidden border-l border-neutral-800 min-[720px]:block">
          {entry.machines.map((m) => (
            <li key={m.id}>
              <Link
                to="/settings/machines/$machine"
                params={{ machine: m.id }}
                aria-current={machine === m.id ? "page" : undefined}
                className={`flex items-baseline justify-between gap-2 rounded-md px-2.5 py-1 text-xs ${machine === m.id ? "bg-neutral-800 text-neutral-50" : "text-neutral-400 hover:bg-neutral-900"}`}
              >
                <span className="min-w-0 truncate">{m.name}</span>
                {m.chip && <span className={`shrink-0 rounded-full border px-1.5 text-[10px] ${chipTone[m.chip]}`}>{m.chip}</span>}
              </Link>
            </li>
          ))}
        </ul>
      )}
      {entry.integrations && entry.integrations.length > 0 && (
        <ul className="mt-0.5 ml-3 hidden border-l border-neutral-800 min-[720px]:block">
          {entry.integrations.map((i) => (
            <li key={i.id}>
              <Link
                to="/settings/integrations/$integration"
                params={{ integration: i.id }}
                aria-current={integration === i.id ? "page" : undefined}
                className={`block rounded-md px-2.5 py-1 text-xs ${integration === i.id ? "bg-neutral-800 text-neutral-50" : "text-neutral-400 hover:bg-neutral-900"}`}
              >
                <span className="block truncate">{i.name}</span>
                <span title={i.summary} className="block truncate text-[11px] text-neutral-500">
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

/**
 * The Settings page (`/settings`): categories on the left in two groups, Fleet and This browser,
 * each with a line of its current values, and the page of the chosen category on the right. Below
 * 720px the nav is one row of categories that scrolls sideways above the page, with no values and
 * no machine or integration entries. An unknown category shows Factory.
 */
export function SettingsPage({ notify, machines, here, state }: PageProps) {
  const { category: named, machine, integration } = useParams({ strict: false });
  const category: Category = machine !== undefined ? "machines" : integration !== undefined ? "integrations" : categoryOf(named);
  const theme = useTheme();
  // The overview follows the events socket, as the Factory view's does: read again when the settings or a status change.
  const { data: overview } = useFactoryOverview(state.factory, state.settings.seq);

  const groups = navEntries({
    factory: overview?.settings,
    projects: state.settings.projects,
    projectFactory: state.settings.project_factory ?? {},
    machines,
    host: state.settings.host,
    schedules: state.settings.schedules,
    // Desktop alerts count as on only where the browser allows them, as their switch does.
    notify: { ...notify.notify, desktop: notify.notify.desktop && notify.desktop === "allowed" },
    theme,
  });
  const props: PageProps = { state, machines, here, notify };
  // A phone shows the categories as one row that scrolls, which cuts the last ones off: the open one is scrolled into sight.
  const nav = useRef<HTMLElement>(null);
  useEffect(() => {
    const open = nav.current?.querySelectorAll('[aria-current="page"]');
    open?.[open.length - 1]?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [category, machine]);

  return (
    <div className="flex h-full flex-col min-[720px]:flex-row">
      <nav ref={nav} aria-label="Settings" className="flex shrink-0 gap-1 overflow-x-auto border-b border-neutral-800 p-2 min-[720px]:w-64 min-[720px]:flex-col min-[720px]:gap-0 min-[720px]:overflow-x-visible min-[720px]:overflow-y-auto min-[720px]:border-r min-[720px]:border-b-0 min-[720px]:p-3">
        {groups.map((group) => (
          <div key={group.title} className="flex gap-1 min-[720px]:mt-3 min-[720px]:flex-col min-[720px]:gap-0">
            <p className="hidden px-2.5 pb-1 text-[11px] font-semibold tracking-wider text-neutral-500 uppercase min-[720px]:block">{group.title}</p>
            {group.entries.map((entry) => (
              <Entry key={entry.category} entry={entry} active={entry.category === category} machine={entry.category === "machines" ? machine : undefined} integration={entry.category === "integrations" ? integration : undefined} />
            ))}
          </div>
        ))}
      </nav>
      <div className="min-h-0 min-w-0 flex-1 overflow-y-auto">
        <div className="mx-auto max-w-3xl px-6 pt-5">
          <PageFor category={category} machine={machine} integration={integration} props={props} />
        </div>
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
    case "machines":
      return machine !== undefined ? <SettingsMachine {...props} machineId={machine} /> : <SettingsMachines {...props} />;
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
