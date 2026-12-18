import type { Limits } from "./api";
import { NO_MAX_LOAD_PER_CORE, NO_MAX_SESSIONS, NO_MIN_FREE_DISK } from "./generated/limits";

const limit = <K extends string>(f: { key: K; label: string; help: string; step: number | "any"; none: number; of: (l: Limits) => number }) => ({
  ...f,
  read: (l: Limits) => (f.of(l) === f.none ? "" : String(f.of(l))),
  saved: (text: string) => (text.trim() !== "" && Number(text) === f.none ? "" : text),
});

export const limitFields = [
  limit({
    key: "max_sessions",
    label: "Max sessions",
    help: "Placement skips this machine while it has this many sessions or more. 0 pauses the machine: placement starts no new runs there.",
    step: 1,
    none: NO_MAX_SESSIONS,
    of: (l) => l.max_sessions,
  }),
  limit({ key: "max_load_per_core", label: "Max load per core", help: "Placement skips it at this load per core or more.", step: "any", none: NO_MAX_LOAD_PER_CORE, of: (l) => l.max_load_per_core }),
  limit({ key: "min_free_disk_gb", label: "Min free disk (GB)", help: "Placement skips it with less free disk than this.", step: "any", none: NO_MIN_FREE_DISK / 1e9, of: (l) => l.min_free_disk / 1e9 }),
];

export type LimitKey = (typeof limitFields)[number]["key"];

export const limitKeys: readonly LimitKey[] = limitFields.map((f) => f.key);

export const limitTexts = (l: Limits | undefined) => Object.fromEntries(limitFields.map((f) => [f.key, l ? f.read(l) : ""])) as Record<LimitKey, string>;

export const savedTexts = (t: Record<LimitKey, string>) => Object.fromEntries(limitFields.map((f) => [f.key, f.saved(t[f.key])])) as Record<LimitKey, string>;
