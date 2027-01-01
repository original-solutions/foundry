import { linkOptions } from "@tanstack/react-router";
import { accountsSummary } from "./accounts";
import { directorDefaults } from "./directorApi";
import type { FactorySettings, MachineHeld, Project, ProjectFactory, SharedSettings } from "./api";
import { settingsLine } from "./factory";
import { offlineCount, rankedMachines, waitingCliUpdates, type MachineView } from "./fleet";
import type { AccountRecord, AccountSettings, AwaySettings } from "./generated/wire";
import { BrainCircuitIcon, LayersIcon, PlugIcon, ShieldCheckIcon, UserRoundIcon } from "./icons";
import { integrationOf } from "./integrations";
import { plural } from "./labels";
import { councilLenses, councilSeats } from "./settingSpots";
import { isPaused } from "./machineApi";
import type { Notify } from "./notify";
import type { ThemeChoice } from "./theme";

export type Category = "factory" | "director" | "council" | "council-gate" | "projects" | "schedules" | "skills" | "machines" | "accounts" | "credentials" | "vims" | "browser" | "labs";

export interface NavInput {
  factory?: FactorySettings;
  director?: SharedSettings["director"];
  council?: SharedSettings["council"];
  projects: Project[];
  projectFactory: Record<string, ProjectFactory>;
  machines: MachineView[];
  host?: SharedSettings["host"];
  schedules?: SharedSettings["schedules"];
  held?: Record<string, MachineHeld>;
  lessons?: SharedSettings["lessons"];
  accounts?: AccountRecord[];
  accountSettings?: AccountSettings;
  notify: Notify;
  theme: ThemeChoice;
  factoryTodo?: number;
}

export interface NavEntry {
  category: Category;
  label: string;
  summary?: string;
  alert?: string;
  machines?: { id: string; name: string; chip?: "offline" | "paused" | "update ready" | "coordinator" }[];
}

export const groupLooks = {
  Operations: { Icon: LayersIcon, colour: "--set-operations" },
  Intelligence: { Icon: BrainCircuitIcon, colour: "--set-intelligence" },
  "Review Gates": { Icon: ShieldCheckIcon, colour: "--set-review-gates" },
  Integrations: { Icon: PlugIcon, colour: "--set-integrations" },
  Personal: { Icon: UserRoundIcon, colour: "--set-personal" },
};

export interface NavGroup {
  title: keyof typeof groupLooks;
  entries: NavEntry[];
}

export const categories: { category: Category; label: string }[] = [
  { category: "factory", label: "Factory" },
  { category: "projects", label: "Projects" },
  { category: "schedules", label: "Schedules" },
  { category: "machines", label: "Machines" },
  { category: "accounts", label: "AI accounts" },
  { category: "skills", label: "Skills" },
  { category: "director", label: "Director" },
  { category: "council", label: "Council" },
  { category: "council-gate", label: "Council Review Gate" },
  { category: "credentials", label: "Credentials" },
  { category: "vims", label: "Vims" },
  { category: "browser", label: "This browser" },
  { category: "labs", label: "Labs" },
];

export const categoryLink = (category: Category) =>
  integrationOf(category) ? linkOptions({ to: "/settings/integrations/$integration", params: { integration: category } }) : linkOptions({ to: "/settings/$category", params: { category } });

export const movedToBrowser: ReadonlyMap<string, string> = new Map([
  ["notifications", "notifications"],
  ["appearance", "theme"],
  ["keyboard", "keyboard"],
]);

export function categoryOf(name: string | undefined): Category {
  if (name === "integrations") return "vims";
  if (name !== undefined && (name === "watching" || movedToBrowser.has(name))) return "browser";
  return categories.find((c) => c.category === name)?.category ?? "factory";
}

function chip(machine: MachineView, held: Record<string, MachineHeld>): NonNullable<NavEntry["machines"]>[number]["chip"] {
  if (machine.status === "offline") return "offline";
  if (isPaused(machine)) return "paused";
  if (machine.sample?.update_ready || waitingCliUpdates([machine], held).length > 0) return "update ready";
  if (machine.acting) return "coordinator";
  return undefined;
}

function schedulesSummary(schedules: SharedSettings["schedules"]): string {
  const all = Object.values(schedules ?? {});
  if (all.length === 0) return "None";
  const paused = all.filter((s) => s.paused).length;
  return paused > 0 ? `${plural(all.length, "schedule")} · ${paused} paused` : plural(all.length, "schedule");
}

function skillsSummary(held: Record<string, MachineHeld> | undefined, lessons: SharedSettings["lessons"]): string {
  const hubs = Object.values(held ?? {}).flatMap((h) => (h.hub ? [h.hub] : []));
  if (hubs.length === 0) return "None";
  const count = new Set(hubs.flatMap((hub) => hub.map((s) => s.name))).size;
  const fresh = Object.keys(lessons ?? {}).length;
  return fresh > 0 ? `${plural(count, "skill")} · ${plural(fresh, "new lesson")}` : plural(count, "skill");
}

export function directorSummary(director: SharedSettings["director"]): string {
  const { needs_info, stuck_retry, answers_per_issue, paused, disputed_finding } = director ?? directorDefaults;
  const line = `needs info: ${needs_info} · retry: ${stuck_retry} · disputed: ${disputed_finding ?? "off"} · ${plural(answers_per_issue, "answer")} per issue`;
  return paused ? `paused · ${line}` : line;
}

function browserSummary({ notify, theme }: Pick<NavInput, "notify" | "theme">): string {
  const on = notify.cards || notify.desktop || notify.away;
  return `${on ? "notifications" : "notifications off"} · ${theme} · keys`;
}

export function watchingLine({ away, machines, held }: { away: AwaySettings | undefined; machines: MachineView[]; held: NavInput["held"] }): string | undefined {
  return away && `digest ${away.digest_at} · ${webhookSummary(machines, held)}`;
}

function webhookSummary(machines: MachineView[], held: NavInput["held"]): string {
  const ranked = rankedMachines(machines);
  const holds = (m: MachineView) => held?.[m.id]?.notify_webhook === true;
  const holding = ranked.filter(holds).length;
  if (holding === 0) return "no webhook";
  const acting = ranked.find((m) => m.acting);
  return `webhook on ${holding} of ${ranked.length}${acting && !holds(acting) ? " · not on the coordinator" : ""}`;
}

export function councilSummary(council: SharedSettings["council"]): string {
  const members = council?.members?.length ?? 0;
  return members > 0 ? plural(members, "voting member") : "Setup required";
}

export function councilGateSummary(council: SharedSettings["council"]): string {
  const gate = council?.gate ?? "off";
  if (gate === "off") return council?.members?.length ? "Off · optional" : "Off · requires Council";
  const lenses = councilLenses.length + (council?.lenses?.length ?? 0);
  return `${gate === "advises" ? "Shadow" : "Decides"} · ${plural(councilSeats(council).length, "seat")} · ${lenses} lenses`;
}

export function navEntries(input: NavInput): NavGroup[] {
  const label = (category: Category) => categories.find((c) => c.category === category)!.label;
  const offline = offlineCount(input.machines);
  const factoryOn = input.projects.filter((p) => input.projectFactory[p.id]?.on).length;
  return [
    {
      title: "Operations",
      entries: [
        { category: "factory", label: label("factory"), summary: input.factory && settingsLine(input.factory), ...(input.factoryTodo ? { alert: `${input.factoryTodo} to do` } : {}) },
        { category: "projects", label: label("projects"), summary: `${plural(input.projects.length, "project")} · factory on ${factoryOn}` },
        { category: "schedules", label: label("schedules"), summary: schedulesSummary(input.schedules) },
        {
          category: "machines",
          label: label("machines"),
          summary: offline > 0 ? `${plural(input.machines.length, "machine")} · ${offline} offline` : plural(input.machines.length, "machine"),
          machines: input.machines.map((m) => {
            const c = chip(m, input.held ?? {});
            return { id: m.id, name: m.name, ...(c && { chip: c }) };
          }),
        },
      ],
    },
    {
      title: "Intelligence",
      entries: [
        { category: "accounts", label: label("accounts"), summary: accountsSummary(input.accounts, input.accountSettings) },
        { category: "skills", label: label("skills"), summary: skillsSummary(input.held, input.lessons) },
        { category: "director", label: label("director"), summary: directorSummary(input.director) },
        { category: "council", label: label("council"), summary: councilSummary(input.council) },
      ],
    },
    {
      title: "Review Gates",
      entries: [{ category: "council-gate", label: label("council-gate"), summary: councilGateSummary(input.council) }],
    },
    {
      title: "Integrations",
      entries: [
        { category: "credentials", label: label("credentials"), summary: "Services and tokens" },
        { category: "vims", label: label("vims"), summary: integrationOf("vims")?.summary(input.host) },
      ],
    },
    {
      title: "Personal",
      entries: [
        { category: "browser", label: label("browser"), summary: browserSummary(input) },
        { category: "labs", label: label("labs"), summary: "Experimental features" },
      ],
    },
  ];
}
