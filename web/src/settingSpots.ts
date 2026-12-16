import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";
import { factoryOverview, type FactorySettings, type SharedSettings } from "./api";
import type { DesktopStatus } from "./AlertsBell";
import { factoryKey } from "./factory";
import { factoryFields, factoryTexts } from "./factoryFields";
import type { MachineView } from "./fleet";
import { vimsFields, vimsSettings, vimsTexts } from "./integrations";
import type { Spot } from "./landing";
import { notifyChoices, type Notify } from "./notify";
import { useTheme, type Theme } from "./theme";

declare module "@tanstack/history" {
  interface HistoryState {
    pick?: number;
  }
}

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
  theme: Theme;
}

const notifyKeys = ["cards", "desktop", "away"] as const;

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

const limits = [
  {
    key: "max_sessions",
    label: "Max sessions",
    help: "Placement skips this machine while it has this many sessions or more. 0 pauses the machine: placement starts no new runs there.",
    value: (m: MachineView) => m.limits && String(m.limits.max_sessions),
  },
  { key: "max_load_per_core", label: "Max load per core", help: "Placement skips it at this load per core or more.", value: (m: MachineView) => m.limits && String(m.limits.max_load_per_core) },
  { key: "min_free_disk_gb", label: "Min free disk (GB)", help: "Placement skips it with less free disk than this.", value: (m: MachineView) => m.limits && String(m.limits.min_free_disk / 1e9) },
] as const;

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
  const desktop = input.desktop === "blocked" ? "Blocked" : input.notify.desktop && input.desktop === "allowed" ? "On" : "Off";
  const notifyValue = { cards: input.notify.cards ? "On" : "Off", desktop, away: input.notify.away ? "On" : "Off" };
  return [
    ...factoryFields.map((f) => setting("/settings/factory", "Factory", f, factory && (f.show ? f.show(factory[f.key]) : String(factory[f.key])))),
    ...input.machines
      .filter((m) => m.listed)
      .flatMap((m) => limits.map((l) => setting(`/settings/machines/${m.id}`, `Machines › ${m.name}`, l, l.value(m) ?? "No limit", "limit placement"))),
    ...vimsFields.map((f) => {
      const raw = vims[f.key];
      const shown = f.show ? f.show(raw) : String(raw);
      return setting("/settings/integrations/vims", "Integrations › Vims", { key: f.key, label: f.name, help: f.help }, shown === "" ? undefined : shown, "vims");
    }),
    ...notifyKeys.map((key) => setting("/settings/notifications", "Notifications", { key, ...notifyChoices[key] }, notifyValue[key], "notify alerts")),
    {
      label: "Theme",
      where: "Appearance",
      help: "Dark or light, kept in this browser.",
      value: input.theme === "dark" ? "Dark" : "Light",
      href: "/settings/appearance",
      words: "Theme Appearance Dark or light, kept in this browser. colour color",
    },
  ];
}

export function useSettingsToFind(input: Omit<FindInput, "factory" | "theme">): Setting[] {
  const { data } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, enabled: false, retry: false });
  const theme = useTheme();
  const factory = data?.settings;
  const { machines, host, notify, desktop } = input;
  return useMemo(() => settingsToFind({ factory, machines, host, notify, desktop, theme }), [factory, machines, host, notify, desktop, theme]);
}
