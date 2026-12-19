import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";
import { factoryOverview, type FactorySettings, type SharedSettings } from "./api";
import type { DesktopStatus } from "./AlertsBell";
import { factoryKey } from "./factory";
import { factoryFields, factoryTexts } from "./factoryFields";
import type { MachineView } from "./fleet";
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
  notify: Notify;
  desktop: DesktopStatus;
  theme: ThemeChoice;
}

const notifyKeys = ["cards", "desktop", "away"] as const;

const themeLabels: Record<ThemeChoice, string> = { dark: "Dark", light: "Light", system: "System" };

const spots = {
  factory: factoryFields.map((f) => f.key),
  notifications: [...notifyKeys],
  vims: vimsFields.map((f) => f.key),
} satisfies Record<string, readonly string[]>;

export type SpotPage = keyof typeof spots;

export const spotOn =
  (page: SpotPage) =>
  (hash: string): Spot | undefined => {
    const at = hash.startsWith("#") ? hash.slice(1) : hash;
    return (spots[page] as readonly string[]).includes(at) ? { mark: at, kept: false } : undefined;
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
  const vims = vimsTexts(vimsSettings(input.host));
  const desktop = input.desktop === "unsupported" ? "Not supported" : input.desktop === "blocked" ? "Blocked" : input.notify.desktop && input.desktop === "allowed" ? "On" : "Off";
  const notifyValue = { cards: input.notify.cards ? "On" : "Off", desktop, away: input.notify.away ? "On" : "Off" };
  return [
    ...factoryFields.map((f) => setting("/settings/factory", "Factory", f, factory && (f.show ? f.show(factory[f.key]) : String(factory[f.key])), f.also)),
    ...input.machines
      .filter((m) => m.listed)
      .flatMap((m) => limitFields.map((l) => setting(`/settings/machines/${m.id}`, `Machines › ${m.name}`, l, (m.limits && l.read(m.limits)) || "No limit", "limit placement"))),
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
  const { machines, host, notify, desktop } = input;
  return useMemo(() => settingsToFind({ factory, machines, host, notify, desktop, theme }), [factory, machines, host, notify, desktop, theme]);
}
