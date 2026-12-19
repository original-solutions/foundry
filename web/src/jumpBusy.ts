import type { Destination } from "./jump";

export function busyOf(d: Destination, resuming: ReadonlyMap<string, string>, starting?: string): string | undefined {
  if (d.kind === "settled" && resuming.has(d.ended.id)) return "Resuming…";
  if (d.kind === "shell" && starting !== undefined && d.workspace === starting) return "Starting…";
  return undefined;
}

export function underWay(resuming: ReadonlyMap<string, string>, shellIn?: string): string | undefined {
  const lines = [...[...resuming.values()].map((name) => `Resuming ${name}…`), ...(shellIn === undefined ? [] : [`Starting a shell in ${shellIn}…`])];
  return lines.length > 0 ? lines.join(" ") : undefined;
}
