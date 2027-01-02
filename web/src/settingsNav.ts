import { linkOptions } from "@tanstack/react-router";
import { accountsAtLimit, accountsSummary } from "./accounts";
import { directorDefaults } from "./directorApi";
import type { FactorySettings, MachineHeld, Project, Schedule, SharedSettings } from "./api";
import { settingsLine } from "./factory";
import { rankedMachines, waitingCliUpdates, type MachineView } from "./fleet";
import type { ReviewGateView } from "./generated/rest";
import type { AccountRecord, AccountSettings, AwaySettings } from "./generated/wire";
import { BrainCircuitIcon, LayersIcon, PlugIcon, ShieldCheckIcon, UserRoundIcon } from "./icons";
import { integrationOf, vimsLimits, vimsSettings } from "./integrations";
import { plural } from "./labels";
import { councilLenses, councilSeats } from "./settingSpots";
import { isPaused } from "./machineApi";
import type { Notify } from "./notify";
import { reviewGateSummary } from "./reviewGateApi";
import { nextRunText, type NextRun } from "./scheduleApi";
import type { ThemeChoice } from "./theme";

export type Category = "factory" | "director" | "council" | "review-gate" | "council-gate" | "projects" | "schedules" | "skills" | "machines" | "accounts" | "credentials" | "vims" | "browser" | "labs";

export interface NavInput {
  factory?: FactorySettings;
  director?: SharedSettings["director"];
  council?: SharedSettings["council"];
  reviewGate?: ReviewGateView;
  projects: Project[];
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
  stopped?: number;
  antigravity?: boolean;
  nextRun?: NextRun;
  now?: number;
  away?: AwaySettings;
}

export interface NavBadge {
  text: string;
  says?: string;
  tone: "err" | "warn" | "new";
}

export interface NavEntry {
  category: Category;
  label: string;
  summary?: string;
  badges?: NavBadge[];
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
  { category: "review-gate", label: "Review Gate" },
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

const counted = (count: number, text: string, tone: NavBadge["tone"]): NavBadge[] => (count > 0 ? [{ text: `${count} ${text}`, tone }] : []);

function machineState(machine: MachineView, held: Record<string, MachineHeld>): "offline" | "paused" | "update ready" | undefined {
  if (machine.status === "offline") return "offline";
  if (isPaused(machine)) return "paused";
  if (machine.sample?.update_ready || waitingCliUpdates([machine], held).length > 0) return "update ready";
  return undefined;
}

function machineBadges(machines: MachineView[], held: Record<string, MachineHeld>): NavBadge[] {
  const states = machines.map((m) => machineState(m, held));
  const count = (state: string) => states.filter((s) => s === state).length;
  const badges = [...counted(count("offline"), "offline", "err"), ...counted(count("paused"), "paused", "warn"), ...counted(count("update ready"), "update ready", "new")];
  return badges.length > 1 ? badges.map(({ text, tone }) => ({ text: text.split(" ")[0], says: text, tone })) : badges;
}

const repeats: [Schedule["when"]["every"], string][] = [
  ["day", "daily"],
  ["weekday", "on weekdays"],
  ["week", "weekly"],
];

function schedulesSummary({ schedules, nextRun, now }: Pick<NavInput, "schedules" | "nextRun" | "now">): string {
  const all = Object.values(schedules ?? {});
  if (all.length === 0) return "None";
  const parts = repeats.map(([every, says]) => ({ count: all.filter((s) => s.when.every === every).length, says })).filter((p) => p.count > 0);
  return [...parts.map((p) => `${p.count} ${p.says}`), ...(nextRun && now !== undefined ? [nextRunText(nextRun, now)] : [])].join(" · ");
}

function skillsSummary(held: Record<string, MachineHeld> | undefined): string {
  const hubs = Object.values(held ?? {}).flatMap((h) => (h.hub ? [h.hub] : []));
  if (hubs.length === 0) return "None";
  return plural(new Set(hubs.flatMap((hub) => hub.map((s) => s.name))).size, "skill");
}

function browserSummary({ notify, theme }: Pick<NavInput, "notify" | "theme">): string {
  const on = notify.cards || notify.desktop || notify.away;
  return `${on ? "notifications" : "notifications off"} · ${theme} · keys`;
}

export function watchingLine({ away, machines, held }: { away: AwaySettings | undefined; machines: MachineView[]; held: NavInput["held"] }): string | undefined {
  return away && `digest ${away.digest_at} · ${webhookSummary(machines, held)}`;
}

const webhookHolders = (machines: MachineView[], held: NavInput["held"]) => rankedMachines(machines).filter((m) => held?.[m.id]?.notify_webhook === true);

function webhookSummary(machines: MachineView[], held: NavInput["held"]): string {
  const ranked = rankedMachines(machines);
  const holders = webhookHolders(machines, held);
  const holding = holders.length;
  if (holding === 0) return "no webhook";
  const acting = ranked.find((m) => m.acting);
  return `webhook on ${holding} of ${ranked.length}${acting && !holders.includes(acting) ? " · not on the coordinator" : ""}`;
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
  const entry = (category: Category, summary: string | undefined, badges: NavBadge[] = []): NavEntry => ({
    category,
    label: categories.find((c) => c.category === category)!.label,
    summary,
    ...(badges.length > 0 && { badges }),
  });
  const stopped = input.stopped ?? 0;
  const stoppedText = `${stopped} stopped`;
  const projects = plural(input.projects.length, "project");
  const paused = Object.values(input.schedules ?? {}).filter((s) => s.paused).length;
  const fresh = Object.keys(input.lessons ?? {}).length;
  const machines = plural(input.machines.length, "machine");
  const noWebhook = input.away !== undefined && webhookHolders(input.machines, input.held).length === 0;
  return [
    {
      title: "Operations",
      entries: [
        entry("factory", input.factory && settingsLine(input.factory), counted(input.factoryTodo ?? 0, "to do", "warn")),
        entry("projects", stopped > 0 ? `${projects} · ${stoppedText}` : projects, stopped > 0 ? [{ text: String(stopped), says: stoppedText, tone: "err" }] : []),
        entry("schedules", schedulesSummary(input), counted(paused, "paused", "warn")),
        entry("machines", vimsSettings(input.host).login.trim() === "" ? machines : `${machines} · Vims`, machineBadges(input.machines, input.held ?? {})),
      ],
    },
    {
      title: "Intelligence",
      entries: [
        entry("accounts", accountsSummary(input.accounts, input.accountSettings, input.antigravity), counted(accountsAtLimit(input.accounts, input.accountSettings), "at limit", "warn")),
        entry("skills", skillsSummary(input.held), fresh > 0 ? [{ text: `${fresh} new`, says: plural(fresh, "new lesson"), tone: "new" }] : []),
        entry("director", (input.director ?? directorDefaults).paused ? "off" : "running"),
        entry("council", councilSummary(input.council)),
      ],
    },
    {
      title: "Review Gates",
      entries: [entry("review-gate", reviewGateSummary(input.reviewGate)), entry("council-gate", councilGateSummary(input.council))],
    },
    {
      title: "Integrations",
      entries: [entry("credentials", "Services and tokens"), entry("vims", vimsLimits(input.host))],
    },
    {
      title: "Personal",
      entries: [entry("browser", browserSummary(input), noWebhook ? [{ text: "no webhook", tone: "warn" }] : []), entry("labs", "Experimental features")],
    },
  ];
}
