import type { Limits } from "./api";
import { NO_MAX_LOAD_PER_CORE, NO_MAX_SESSIONS } from "./generated/limits";

export const limitFields = [
  {
    key: "max_sessions",
    label: "Max sessions",
    help: "Placement skips this machine while it has this many sessions or more. 0 pauses the machine: placement starts no new runs there.",
    step: 1,
    read: (l: Limits) => (l.max_sessions === NO_MAX_SESSIONS ? "" : String(l.max_sessions)),
  },
  { key: "max_load_per_core", label: "Max load per core", help: "Placement skips it at this load per core or more.", step: "any", read: (l: Limits) => (l.max_load_per_core === NO_MAX_LOAD_PER_CORE ? "" : String(l.max_load_per_core)) },
  { key: "min_free_disk_gb", label: "Min free disk (GB)", help: "Placement skips it with less free disk than this.", step: "any", read: (l: Limits) => (l.min_free_disk === 0 ? "" : String(l.min_free_disk / 1e9)) },
] as const;

export type LimitKey = (typeof limitFields)[number]["key"];

export const limitKeys: readonly LimitKey[] = limitFields.map((f) => f.key);

export const limitTexts = (l: Limits | undefined) => Object.fromEntries(limitFields.map((f) => [f.key, l ? f.read(l) : ""])) as Record<LimitKey, string>;
