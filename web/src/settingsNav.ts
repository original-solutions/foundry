import { accountsSummary, providerLabel } from "./accounts";
import { directorDefaults } from "./directorApi";
import type { FactorySettings, MachineHeld, Project, ProjectFactory, SharedSettings } from "./api";
import { settingsLine } from "./factory";
import { offlineCount, rankedMachines, waitingCliUpdates, type MachineView } from "./fleet";
import type { AccountRecord, AccountSettings, AwaySettings } from "./generated/wire";
import { integrations } from "./integrations";
import { plural } from "./labels";
import { FACTORYS, seatNamed } from "./settingSpots";
import { isPaused } from "./machineApi";
import type { Notify } from "./notify";
import type { ThemeChoice } from "./theme";

export type Category = "factory" | "director" | "council" | "projects" | "schedules" | "skills" | "machines" | "accounts" | "integrations" | "notifications" | "appearance" | "keyboard";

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
  away?: AwaySettings;
  theme: ThemeChoice;
  factoryTodo?: number;
}

export interface NavEntry {
  category: Category;
  label: string;
  summary?: string;
  alert?: string;
  machines?: { id: string; name: string; chip?: "offline" | "paused" | "update ready" | "coordinator" }[];
  integrations?: { id: string; name: string; summary: string }[];
}

export interface NavGroup {
  title: "Fleet" | "This browser";
  entries: NavEntry[];
}

export const categories: { category: Category; label: string }[] = [
  { category: "factory", label: "Factory" },
  { category: "director", label: "Director" },
  { category: "council", label: "Council" },
  { category: "projects", label: "Projects" },
  { category: "schedules", label: "Schedules" },
  { category: "skills", label: "Skills" },
  { category: "machines", label: "Machines" },
  { category: "accounts", label: "AI accounts" },
  { category: "integrations", label: "Integrations" },
  { category: "notifications", label: "Notifications" },
  { category: "appearance", label: "Appearance" },
  { category: "keyboard", label: "Keyboard" },
];

export function categoryOf(name: string | undefined): Category {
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

function notifySummary({ notify, away, machines, held }: Pick<NavInput, "notify" | "away" | "machines" | "held">): string {
  const on = [notify.cards && "cards", notify.desktop && "desktop", notify.away && "catch-up"].filter((s): s is string => s !== false);
  const browser = on.length > 0 ? on.join(" · ") : "all off";
  return away === undefined ? browser : `${browser} · digest ${away.digest_at} · ${webhookSummary(machines, held)}`;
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
  const seats = [council?.correctness, council?.shipping_risk, council?.intent].map((seat) => {
    const agent = seatNamed(seat);
    return agent ? `${providerLabel(agent.provider)} ${agent.model}` : seat?.model;
  });
  if (seats.every((seat) => !seat)) return `${FACTORYS} model`;
  return seats.map((seat) => seat || FACTORYS).join(" · ");
}

export function navEntries(input: NavInput): NavGroup[] {
  const label = (category: Category) => categories.find((c) => c.category === category)!.label;
  const offline = offlineCount(input.machines);
  const factoryOn = input.projects.filter((p) => input.projectFactory[p.id]?.on).length;
  return [
    {
      title: "Fleet",
      entries: [
        { category: "factory", label: label("factory"), summary: input.factory && settingsLine(input.factory), ...(input.factoryTodo ? { alert: `${input.factoryTodo} to do` } : {}) },
        { category: "director", label: label("director"), summary: directorSummary(input.director) },
        { category: "council", label: label("council"), summary: councilSummary(input.council) },
        { category: "projects", label: label("projects"), summary: `${plural(input.projects.length, "project")} · factory on ${factoryOn}` },
        { category: "schedules", label: label("schedules"), summary: schedulesSummary(input.schedules) },
        { category: "skills", label: label("skills"), summary: skillsSummary(input.held, input.lessons) },
        {
          category: "machines",
          label: label("machines"),
          summary: offline > 0 ? `${plural(input.machines.length, "machine")} · ${offline} offline` : plural(input.machines.length, "machine"),
          machines: input.machines.map((m) => {
            const c = chip(m, input.held ?? {});
            return { id: m.id, name: m.name, ...(c && { chip: c }) };
          }),
        },
        { category: "accounts", label: label("accounts"), summary: accountsSummary(input.accounts, input.accountSettings) },
        {
          category: "integrations",
          label: label("integrations"),
          integrations: integrations.map((i) => ({ id: i.id, name: i.label, summary: i.summary(input.host) })),
        },
      ],
    },
    {
      title: "This browser",
      entries: [
        { category: "notifications", label: label("notifications"), summary: notifySummary(input) },
        { category: "appearance", label: label("appearance"), summary: input.theme },
        { category: "keyboard", label: label("keyboard") },
      ],
    },
  ];
}
