import type { Limits } from "./api";
import { NO_MAX_LOAD_PER_CORE, NO_MAX_SESSIONS, NO_MIN_FREE_DISK } from "./generated/limits";

const limit = <K extends string>(f: { key: K; label: string; help: string; none: number; of: (l: Limits) => number }) => ({
  ...f,
  read: (l: Limits) => (f.of(l) === f.none ? "" : String(f.of(l))),
  saved: (text: string) => (text.trim() !== "" && Number(text) === f.none ? "" : text),
});

export const limitFields = [
  limit({
    key: "max_sessions",
    label: "Max sessions",
    help: "Placement skips this machine while it has this many sessions or more. 0 pauses the machine: placement starts no new runs there.",
    none: NO_MAX_SESSIONS,
    of: (l) => l.max_sessions,
  }),
  limit({ key: "max_load_per_core", label: "Max load per core", help: "Placement skips it at this load per core or more.", none: NO_MAX_LOAD_PER_CORE, of: (l) => l.max_load_per_core }),
  limit({ key: "min_free_disk_gb", label: "Min free disk (GB)", help: "Placement skips it with less free disk than this.", none: NO_MIN_FREE_DISK / 1e9, of: (l) => l.min_free_disk / 1e9 }),
];

export type LimitField = (typeof limitFields)[number];

export type LimitKey = (typeof limitFields)[number]["key"];

export const limitKeys: readonly LimitKey[] = limitFields.map((f) => f.key);

export const limitTexts = (l: Limits | undefined) => Object.fromEntries(limitFields.map((f) => [f.key, l ? f.read(l) : ""])) as Record<LimitKey, string>;

export const savedTexts = (t: Record<LimitKey, string>) => Object.fromEntries(limitFields.map((f) => [f.key, f.saved(t[f.key])])) as Record<LimitKey, string>;

export function limitsInEffect(own: Limits | undefined, fleet: Limits | undefined): Limits | undefined {
  if (!own || !fleet) return own ?? fleet;
  return {
    max_sessions: own.max_sessions === NO_MAX_SESSIONS ? fleet.max_sessions : own.max_sessions,
    max_load_per_core: own.max_load_per_core === NO_MAX_LOAD_PER_CORE ? fleet.max_load_per_core : own.max_load_per_core,
    min_free_disk: own.min_free_disk === NO_MIN_FREE_DISK ? fleet.min_free_disk : own.min_free_disk,
  };
}

export const limitSteps: Record<LimitKey, { step: number; start: number; least: number; unit?: string }> = {
  max_sessions: { step: 1, start: 2, least: 0 },
  max_load_per_core: { step: 0.5, start: 2, least: 0.5 },
  min_free_disk_gb: { step: 10, start: 50, least: 10, unit: "GB" },
};

export function limitShown(key: LimitKey, text: string): string {
  const n = Number(text);
  if (text.trim() === "" || Number.isNaN(n)) return text;
  return key === "max_load_per_core" && Number.isInteger(n) ? n.toFixed(1) : String(n);
}

export function shownLimit(key: LimitKey, text: string): string {
  const unit = limitSteps[key].unit;
  return text.trim() === "" ? "none" : `${limitShown(key, text)}${unit ? ` ${unit}` : ""}`;
}

export function limitStepped(key: LimitKey, text: string, by: -1 | 1): string {
  const { step, start, least } = limitSteps[key];
  const n = Number(text);
  if (text.trim() === "" || Number.isNaN(n)) return String(start);
  const next = by === 1 ? (Math.floor(n / step + 1e-9) + 1) * step : (Math.ceil(n / step - 1e-9) - 1) * step;
  return String(Number(Math.max(least, next).toFixed(3)));
}
