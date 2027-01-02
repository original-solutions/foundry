import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";
import { factoryOverview, type FactorySettings, type Limits, type SharedSettings } from "./api";
import { providerLabel, sessionDefaults, startEffort, type SessionProvider } from "./accounts";
import type { DesktopStatus } from "./AlertsBell";
import { directorDefaults } from "./directorApi";
import { factoryKey } from "./factory";
import { factoryFields, factorySpots, factoryTexts } from "./factoryFields";
import { ANTIGRAVITY_SEATS_OPEN } from "./generated/limits";
import type { MachineView } from "./fleet";
import type { AccountSettings, CouncilLens, CouncilSeat, CouncilSettings, DirectorSettings, DisputedFindingMode, NeedsInfoMode, StuckRetryMode } from "./generated/wire";
import { vimsFields, vimsSettings, vimsTexts } from "./integrations";
import type { Spot } from "./landing";
import { limitFields } from "./machineLimits";
import { notifyChoices, type Notify } from "./notify";
import { experiments, useEnabledExperiments } from "./experiments";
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
  fleetLimits?: Limits;
  host?: SharedSettings["host"];
  director?: DirectorSettings;
  council?: CouncilSettings;
  accounts?: AccountSettings;
  notify: Notify;
  desktop: DesktopStatus;
  theme: ThemeChoice;
  experiments?: readonly string[];
  detailedSessions?: boolean;
}

const notifyKeys = ["cards", "desktop", "away"] as const;

const themeLabels: Record<ThemeChoice, string> = { dark: "Dark", light: "Light", system: "System" };

export type DirectorMode = NeedsInfoMode | StuckRetryMode | DisputedFindingMode;

export const directorModeText: Record<DirectorMode, string> = { off: "Off", draft: "Draft", send: "Send", rule: "Rule" };


export const directorCopy = {
  paused: { label: "Run the Director", help: "While it is off, drafts stay, nothing is sent, and no ruling is asked." },
  needs_info: { label: "Run needs info", help: "The run asked questions before building." },
  stuck_retry: { label: "Stuck on a fault that is not the run's", help: "A server error from the model, or a required check that is red on main too. The factory writes the retry itself." },
  disputed_finding: { label: "Disputed finding", help: "When a build session disputes a review finding, the Director rules on it with no person: wrong, stands or unsure." },
  answers_per_issue: { label: "Answers per issue", help: "A run that stops again after the Director answered goes to you." },
  compact_at: { label: "Compact at", help: "The Director's conversation is built again from its records when it reaches this many tokens." },
  days_kept: { label: "Days kept", help: "Events older than this are summarised by a hand-off, then discarded." },
} as const;

export const defaultsCopy = {
  model: { label: "Model", help: "The model a new session starts with." },
  effort: { label: "Effort", help: "The effort a new session starts with." },
} as const;

export const effortHelp = (effort: string) => (startEffort(effort) === effort ? defaultsCopy.effort.help : "Not a known effort, so a new session starts at high.");

export const machinePauseCopy = {
  label: "Take new work",
  help: (name: string) =>
    `A paused ${name} takes no new factory run, gate, review-gate round, Director session or ruling, and no task Foundry chooses a machine for. A task started on it by name still starts, work already on it carries on, and its limits stay as they are.`,
};

export const detailedSessionsCopy = {
  key: "detailed-sessions",
  label: "Detailed sessions",
  help: "Show each command, its output and a summary of Claude’s thinking in session terminals, instead of folding them into one line.",
};

export const FACTORYS = "Factory's";

export const councilLenses = [
  { lens: "correctness", label: "Correctness", help: "Does the change work, and is it tested?" },
  { lens: "shipping_risk", label: "Shipping risk", help: "What breaks if it’s wrong, and how hard is it to undo?" },
  { lens: "intent", label: "Intent", help: "Does the change do what the issue asked, and nothing else?" },
] as const;

export type CouncilPart = "model" | "effort" | "agent" | "codex_model" | "codex_effort" | "grok_model" | "grok_effort" | "antigravity_model";

export const councilParts: { part: CouncilPart; label: string }[] = [
  { part: "agent", label: "agent" },
  { part: "model", label: "model" },
  { part: "effort", label: "effort" },
  { part: "codex_model", label: "Codex model" },
  { part: "codex_effort", label: "Codex effort" },
  { part: "grok_model", label: "Grok model" },
  { part: "grok_effort", label: "Grok effort" },
  { part: "antigravity_model", label: "Antigravity model" },
];

export type CouncilTexts = Record<string, string | undefined>;

export interface Lens {
  lens: CouncilLens;
  label: string;
  help: string;
}

export const lensNamed = (lens: CouncilLens, added: CouncilSettings["lenses"] = []): Lens => allLenses(added).find((l) => l.lens === lens) ?? { lens, label: "Unknown lens", help: "This build does not know this lens. Choose another before you save." };

export const allLenses = (added: CouncilSettings["lenses"] = []): Lens[] => [...councilLenses, ...added.map(({ id, name, question }) => ({ lens: id as CouncilLens, label: name, help: question }))];

export function seatLabels(lenses: readonly CouncilLens[], added?: CouncilSettings["lenses"]): string[] {
  return lenses.map((lens, i) => {
    const { label } = lensNamed(lens, added);
    return lenses.filter((l) => l === lens).length > 1 ? `${label} ${lenses.slice(0, i + 1).filter((l) => l === lens).length}` : label;
  });
}

export interface SeatRow {
  id: string;
  lens: CouncilLens;
  label: string;
  help: string;
  seat?: CouncilSeat;
}

export function councilSeats(council: CouncilSettings | undefined): SeatRow[] {
  const seats = council?.seats?.length ? council.seats.map((seat, i) => ({ id: `seats_${i}`, lens: seat.lens, seat })) : councilLenses.map(({ lens }) => ({ id: lens, lens, seat: council?.[lens] }));
  const labels = seatLabels(seats.map((s) => s.lens), council?.lenses);
  return seats.map((s, i) => ({ ...s, label: labels[i]!, help: lensNamed(s.lens, council?.lenses).help }));
}

export const seatFields = ({ id, label, help }: Omit<SeatRow, "seat" | "lens">) => councilParts.map((p) => ({ key: `${id}_${p.part}`, id, part: p.part, label: `${label} ${p.label}`, help }));

export const seatNamed = (seat: CouncilSeat | undefined) => seat?.agent ?? (seat?.codex && ({ provider: "codex", ...seat.codex } as const));

export const councilTexts = (council: CouncilSettings | undefined): CouncilTexts =>
  Object.fromEntries(
    councilSeats(council).flatMap(({ id, seat }) => {
      const named = seatNamed(seat);
      const on = (agent: SessionProvider) => (named?.provider === agent ? named : undefined);
      const parts: Record<CouncilPart, string | undefined> = {
        model: seat?.model,
        effort: seat?.effort,
        agent: named?.provider ?? "claude",
        codex_model: on("codex")?.model,
        codex_effort: on("codex")?.effort,
        grok_model: on("grok")?.model,
        grok_effort: on("grok")?.effort,
        antigravity_model: on("antigravity")?.model,
      };
      return Object.entries(parts).map(([part, value]) => [`${id}_${part}`, value || undefined]);
    }),
  );

export function councilShown(part: CouncilPart, value: string | undefined): string {
  if (part === "agent") return providerLabel(value ?? "claude");
  return value || (part === "model" || part === "effort" ? FACTORYS : "");
}

const partAgent: Record<Exclude<CouncilPart, "agent">, SessionProvider> = {
  model: "claude",
  effort: "claude",
  codex_model: "codex",
  codex_effort: "codex",
  grok_model: "grok",
  grok_effort: "grok",
  antigravity_model: "antigravity",
};

export function seatAgents(): SessionProvider[] {
  return (["claude", "codex", "grok", "antigravity"] as const).filter((agent) => agent !== "antigravity" || ANTIGRAVITY_SEATS_OPEN);
}

export const seatAgent = (texts: CouncilTexts, id: string): SessionProvider => seatAgents().find((agent) => agent === texts[`${id}_agent`]) ?? "claude";

export const onSeat = (texts: CouncilTexts, field: { id: string; part: CouncilPart }) => field.part === "agent" || partAgent[field.part] === seatAgent(texts, field.id);

const partOpen = (part: CouncilPart) => part === "agent" || seatAgents().includes(partAgent[part]);

const seatId = new RegExp(`^(seats_\\d+|${councilLenses.map((l) => l.lens).join("|")})$`);

const councilSpot = (at: string) => councilParts.some(({ part }) => at.endsWith(`_${part}`) && seatId.test(at.slice(0, -part.length - 1)) && partOpen(part));

const councilFields = (council: CouncilSettings | undefined, texts: CouncilTexts) =>
  councilSeats(council)
    .flatMap(seatFields)
    .filter((f) => partOpen(f.part) && onSeat(texts, f));

const directorKeys = Object.keys(directorCopy) as (keyof typeof directorCopy)[];
const directorModeKeys: (keyof typeof directorCopy)[] = ["needs_info", "stuck_retry", "disputed_finding"];

const defaultsKeys = Object.keys(defaultsCopy) as (keyof typeof defaultsCopy)[];

const among = (keys: () => readonly string[]) => (at: string) => keys().includes(at);

const spots = {
  labs: among(() => [...experiments.map((e) => e.key), detailedSessionsCopy.key]),
  factory: among(factorySpots),
  browser: among(() => [...notifyKeys, "notifications", "theme", "keyboard"]),
  vims: among(() => vimsFields.map((f) => f.key)),
  director: among(() => directorKeys),
  accounts: among(() => defaultsKeys),
  "council-gate": councilSpot,
  machine: among(() => ["pause"]),
} satisfies Record<string, (at: string) => boolean>;

export type SpotPage = keyof typeof spots;

export const spotOn =
  (page: SpotPage) =>
  (hash: string): Spot | undefined => {
    const at = hash.startsWith("#") ? hash.slice(1) : hash;
    return spots[page](at) ? { mark: at, kept: false } : undefined;
  };

function setting(page: string, where: string, field: { key: string; label: string; help: string }, value: string | undefined, also = ""): Setting {
  return {
    label: field.label,
    where,
    help: field.help,
    ...(value !== undefined && { value }),
    href: `${page}#${field.key}`,
    words: [field.label, where, field.help, value ?? "", also].join(" "),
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
    paused: director.paused ? "Paused" : "Running",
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
    ...directorKeys.map((key) => setting("/settings/director", "Director", { key, ...directorCopy[key] }, directorValue[key], directorModeKeys.includes(key) ? "director mode drafts" : key === "paused" ? "director drafts pause" : "director drafts")),
    ...councilFields(input.council, council).map((f) => setting("/settings/council-gate", "Council Review Gate", f, councilShown(f.part, council[f.key]), "council seat")),
    setting("/settings/accounts", "AI accounts", { key: "model", ...defaultsCopy.model }, defaults.model, "default new session"),
    setting("/settings/accounts", "AI accounts", { key: "effort", label: defaultsCopy.effort.label, help: effortHelp(defaults.effort) }, defaults.effort, "default new session"),
    {
      label: "Account access",
      where: "Settings › AI accounts",
      help: "Sign in to Grok and Antigravity on each machine, and turn Claude and Codex accounts on or off.",
      value: undefined,
      href: "/settings/accounts/access",
      words: "Account access Settings AI accounts provider access grok antigravity sign in disable enable disabled account",
    },
    ...limitFields.map((l) => setting("/settings/machines", "Machines › All machines", l, (input.fleetLimits && l.read(input.fleetLimits)) || "No limit", "limit placement fleet default")),
    ...input.machines
      .filter((m) => m.listed)
      .flatMap((m) => [
        setting(`/settings/machines/${m.id}`, `Machines › ${m.name}`, { key: "pause", label: machinePauseCopy.label, help: machinePauseCopy.help(m.name) }, m.paused ? "Paused" : "Taking work", "paused stop"),
        ...limitFields.map((l) => setting(`/settings/machines/${m.id}`, `Machines › ${m.name}`, l, (m.limits && l.read(m.limits)) || "No limit", "limit placement")),
      ]),
    ...vimsFields.map((f) => {
      const raw = vims[f.key];
      const shown = f.show ? f.show(raw) : String(raw);
      return setting("/settings/integrations/vims", "Vims", { key: f.key, label: f.name, help: f.help }, shown === "" ? undefined : shown, "vims");
    }),
    ...notifyKeys.map((key) => setting("/settings/browser", "This browser", { key, ...notifyChoices[key] }, notifyValue[key], "notify alerts notifications")),
    {
      label: "Theme",
      where: "This browser",
      help: "Dark, light or system, kept in this browser.",
      value: themeLabels[input.theme],
      href: "/settings/browser#theme",
      words: "Theme This browser Appearance Dark, light or system, kept in this browser. colour color device",
    },
    ...experiments.map((e) => setting("/settings/labs", "Labs", { key: e.key, label: e.title, help: e.help }, input.experiments?.includes(e.key) ? "On" : "Off", "experiment experimental")),
    setting("/settings/labs", "Labs", detailedSessionsCopy, input.detailedSessions ? "On" : "Off", "experiment experimental"),
  ];
}

export function useSettingsToFind(input: Omit<FindInput, "factory" | "theme" | "experiments">): Setting[] {
  const { data } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, enabled: false, retry: false });
  const theme = useThemeChoice();
  const enabled = useEnabledExperiments();
  const factory = data?.settings;
  const { machines, fleetLimits, host, director, council, accounts, notify, desktop, detailedSessions } = input;
  return useMemo(
    () => settingsToFind({ factory, machines, fleetLimits, host, director, council, accounts, notify, desktop, theme, experiments: enabled, detailedSessions }),
    [factory, machines, fleetLimits, host, director, council, accounts, notify, desktop, theme, enabled, detailedSessions],
  );
}
