import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";
import { factoryOverview, type FactorySettings, type SharedSettings } from "./api";
import { sessionDefaults, startEffort } from "./accounts";
import type { DesktopStatus } from "./AlertsBell";
import { directorDefaults } from "./directorApi";
import { factoryKey } from "./factory";
import { agentText, codexTexts, factoryFields, factorySpots, factoryTexts } from "./factoryFields";
import { CODEX_OPEN } from "./generated/limits";
import type { MachineView } from "./fleet";
import type { AccountSettings, CouncilSettings, DirectorSettings, DisputedFindingMode, NeedsInfoMode, StuckRetryMode } from "./generated/wire";
import { vimsFields, vimsSettings, vimsTexts } from "./integrations";
import type { Spot } from "./landing";
import { limitFields } from "./machineLimits";
import { notifyChoices, type Notify } from "./notify";
import { useThemeChoice, type ThemeChoice } from "./theme";

let picks = 0;

export function pickSetting(href: string) {
  picks += 1;
  return { href, state: { pick: picks } };
}

export interface Setting {
  label: string;
  where: string;
  help: string;
  value?: string;
  href: string;
  words: string;
}

export interface FindInput {
  factory?: FactorySettings;
  machines: MachineView[];
  host?: SharedSettings["host"];
  director?: DirectorSettings;
  council?: CouncilSettings;
  accounts?: AccountSettings;
  notify: Notify;
  desktop: DesktopStatus;
  theme: ThemeChoice;
}

const notifyKeys = ["cards", "desktop", "away"] as const;

const themeLabels: Record<ThemeChoice, string> = { dark: "Dark", light: "Light", system: "System" };

export type DirectorMode = NeedsInfoMode | StuckRetryMode | DisputedFindingMode;

export const directorModeText: Record<DirectorMode, string> = { off: "Off", draft: "Draft", send: "Send", rule: "Rule" };

const noEffectYet = "This is saved, but has no effect yet.";

export const directorCopy = {
  paused: { label: "Pause Director", help: "Drafts stay. Nothing is sent, and no ruling is asked." },
  needs_info: { label: "Run needs info", help: "The run asked questions before building." },
  stuck_retry: { label: "Stuck on a fault that is not the run's", help: "A server error from the model, or a required check that is red on main too. The factory writes the retry itself." },
  disputed_finding: { label: "Disputed finding", help: "When a build session disputes a review finding, the Director rules on it with no person: wrong, stands or unsure." },
  answers_per_issue: { label: "Answers per issue", help: "A run that stops again after the Director answered goes to you." },
  compact_at: { label: "Compact at", help: "The Director's conversation is built again from its records when it reaches this many tokens.", note: noEffectYet },
  days_kept: { label: "Days kept", help: "Events older than this are summarised by a hand-off, then discarded.", note: noEffectYet },
} as const;

export const defaultsCopy = {
  model: { label: "Model", help: "The model a new session starts with." },
  effort: { label: "Effort", help: "The effort a new session starts with." },
} as const;

export const effortHelp = (effort: string) => (startEffort(effort) === effort ? defaultsCopy.effort.help : "Not a known effort, so a new session starts at high.");

export const machinePauseCopy = {
  label: "Pause this machine",
  help: (name: string) =>
    `A paused ${name} takes no new factory run, gate, review-gate round, Director session or ruling, and no task Foundry chooses a machine for. A task started on it by name still starts, work already on it carries on, and its limits stay as they are.`,
};

export const FACTORYS = "Factory's";

export const councilLenses = [
  { lens: "correctness", label: "Correctness", help: "Does the change work, and is it tested?" },
  { lens: "shipping_risk", label: "Shipping risk", help: "What breaks if it is wrong, and how hard is it to undo?" },
  { lens: "intent", label: "Intent", help: "Does the change do what the issue asked, and nothing else?" },
] as const;

export type CouncilLens = (typeof councilLenses)[number]["lens"];

export type CouncilPart = "model" | "effort" | "agent" | "codex_model" | "codex_effort";

export type CouncilKey = `${CouncilLens}_${CouncilPart}`;

export const councilParts: { part: CouncilPart; label: string }[] = [
  { part: "agent", label: "agent" },
  { part: "model", label: "model" },
  { part: "effort", label: "effort" },
  { part: "codex_model", label: "Codex model" },
  { part: "codex_effort", label: "Codex effort" },
];

export const everyCouncilField = councilLenses.flatMap((l) =>
  councilParts.map((p) => ({ key: `${l.lens}_${p.part}` as CouncilKey, lens: l.lens, part: p.part, label: `${l.label} ${p.label}`, help: l.help })),
);

export type CouncilTexts = Record<CouncilKey, string | undefined>;

export const councilTexts = (council: CouncilSettings | undefined): CouncilTexts =>
  Object.fromEntries(
    councilLenses.flatMap(({ lens }) => {
      const seat = council?.[lens];
      const parts = { model: seat?.model, effort: seat?.effort, ...codexTexts(seat?.codex) };
      return Object.entries(parts).map(([part, value]) => [`${lens}_${part}`, value || undefined]);
    }),
  ) as CouncilTexts;

export function councilShown(part: CouncilPart, value: string | undefined): string {
  if (part === "agent") return agentText(value);
  return value || (part === "model" || part === "effort" ? FACTORYS : "");
}

const councilSpots = () => everyCouncilField.filter((f) => CODEX_OPEN.seats || f.part === "model" || f.part === "effort");

export const seatOnCodex = (texts: CouncilTexts, lens: CouncilLens) => CODEX_OPEN.seats && texts[`${lens}_agent`] === "codex";

export const ofCodex = (part: CouncilPart) => part === "codex_model" || part === "codex_effort";

const councilFields = (texts: CouncilTexts) => councilSpots().filter((f) => f.part === "agent" || ofCodex(f.part) === seatOnCodex(texts, f.lens));

const directorKeys = Object.keys(directorCopy) as (keyof typeof directorCopy)[];
const directorModeKeys: (keyof typeof directorCopy)[] = ["needs_info", "stuck_retry", "disputed_finding"];

const defaultsKeys = Object.keys(defaultsCopy) as (keyof typeof defaultsCopy)[];

const spots = {
  factory: factorySpots,
  notifications: () => notifyKeys,
  vims: () => vimsFields.map((f) => f.key),
  director: () => directorKeys,
  accounts: () => defaultsKeys,
  council: () => councilSpots().map((f) => f.key),
  machine: () => ["pause"],
} satisfies Record<string, () => readonly string[]>;

export type SpotPage = keyof typeof spots;

export const spotOn =
  (page: SpotPage) =>
  (hash: string): Spot | undefined => {
    const at = hash.startsWith("#") ? hash.slice(1) : hash;
    return (spots[page]() as readonly string[]).includes(at) ? { mark: at, kept: false } : undefined;
  };

function setting(page: string, where: string, field: { key: string; label: string; help: string; note?: string }, value: string | undefined, also = ""): Setting {
  const help = field.note ? `${field.help} ${field.note}` : field.help;
  return {
    label: field.label,
    where,
    help,
    ...(value !== undefined && { value }),
    href: `${page}#${field.key}`,
    words: [field.label, where, help, value ?? "", also].join(" "),
  };
}

export function settingsToFind(input: FindInput): Setting[] {
  const factory = input.factory && factoryTexts(input.factory);
  const council = councilTexts(input.council);
  const vims = vimsTexts(vimsSettings(input.host));
  const desktop = input.desktop === "unsupported" ? "Not supported" : input.desktop === "blocked" ? "Blocked" : input.notify.desktop && input.desktop === "allowed" ? "On" : "Off";
  const notifyValue = { cards: input.notify.cards ? "On" : "Off", desktop, away: input.notify.away ? "On" : "Off" };
  const director = input.director ?? directorDefaults;
  const mode = (m: DirectorMode) => directorModeText[m] ?? String(m);
  const directorValue = {
    paused: director.paused ? "On" : "Off",
    needs_info: mode(director.needs_info),
    stuck_retry: mode(director.stuck_retry),
    disputed_finding: mode(director.disputed_finding ?? "off"),
    answers_per_issue: String(director.answers_per_issue),
    compact_at: String(director.compact_at ?? directorDefaults.compact_at),
    days_kept: String(director.days_kept ?? directorDefaults.days_kept),
  };
  const defaults = sessionDefaults(input.accounts);
  return [
    ...factoryFields(factory).map((f) => setting("/settings/factory", "Factory", f, factory && (f.show ? f.show(factory[f.key]) : String(factory[f.key])), f.also)),
    ...directorKeys.map((key) => setting("/settings/director", "Director", { key, ...directorCopy[key] }, directorValue[key], directorModeKeys.includes(key) ? "director mode drafts" : "director drafts")),
    ...councilFields(council).map((f) => setting("/settings/council", "Council", f, councilShown(f.part, council[f.key]), "council seat")),
    setting("/settings/accounts", "AI accounts", { key: "model", ...defaultsCopy.model }, defaults.model, "default new session"),
    setting("/settings/accounts", "AI accounts", { key: "effort", label: defaultsCopy.effort.label, help: effortHelp(defaults.effort) }, defaults.effort, "default new session"),
    ...input.machines
      .filter((m) => m.listed)
      .flatMap((m) => [
        setting(`/settings/machines/${m.id}`, `Machines › ${m.name}`, { key: "pause", label: machinePauseCopy.label, help: machinePauseCopy.help(m.name) }, m.paused ? "Paused" : "Taking work", "paused stop"),
        ...limitFields.map((l) => setting(`/settings/machines/${m.id}`, `Machines › ${m.name}`, l, (m.limits && l.read(m.limits)) || "No limit", "limit placement")),
      ]),
    ...vimsFields.map((f) => {
      const raw = vims[f.key];
      const shown = f.show ? f.show(raw) : String(raw);
      return setting("/settings/integrations/vims", "Integrations › Vims", { key: f.key, label: f.name, help: f.help }, shown === "" ? undefined : shown, "vims");
    }),
    ...notifyKeys.map((key) => setting("/settings/notifications", "Notifications", { key, ...notifyChoices[key] }, notifyValue[key], "notify alerts")),
    {
      label: "Theme",
      where: "Appearance",
      help: "Dark, light or system, kept in this browser.",
      value: themeLabels[input.theme],
      href: "/settings/appearance",
      words: "Theme Appearance Dark, light or system, kept in this browser. colour color device",
    },
  ];
}

export function useSettingsToFind(input: Omit<FindInput, "factory" | "theme">): Setting[] {
  const { data } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, enabled: false, retry: false });
  const theme = useThemeChoice();
  const factory = data?.settings;
  const { machines, host, director, council, accounts, notify, desktop } = input;
  return useMemo(
    () => settingsToFind({ factory, machines, host, director, council, accounts, notify, desktop, theme }),
    [factory, machines, host, director, council, accounts, notify, desktop, theme],
  );
}
