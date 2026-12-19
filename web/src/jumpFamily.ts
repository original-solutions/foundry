import type { Destination } from "./jump";

export const NEW_SHELL = "New shell in";

export function familyOf(d: Destination): string | undefined {
  if (d.kind === "command") return d.command.family;
  if (d.kind === "shell") return NEW_SHELL;
  return undefined;
}

export function memberName(d: Destination, family: string): string {
  return d.title.startsWith(family) ? d.title.slice(family.length).trim() : d.title;
}

export function kinOf(all: Destination[], family: string): Destination[] {
  return all.filter((d) => familyOf(d) === family);
}

export function fold(shown: Destination[]): Destination[] {
  const kin = new Map<string, Destination[]>();
  for (const d of shown) {
    const family = familyOf(d);
    if (family !== undefined) kin.set(family, [...(kin.get(family) ?? []), d]);
  }
  return shown.flatMap((d) => {
    const family = familyOf(d);
    const members = family === undefined ? [] : (kin.get(family) ?? []);
    if (family === undefined || members.length < 2) return [d];
    if (members[0] !== d) return [];
    const names = members.map((m) => memberName(m, family));
    const on = members.flatMap((m, i) => (m.kind === "command" && m.command.hint === "On" ? [names[i]] : []));
    return [{ kind: "family" as const, key: `family:${family}`, family, members, names, on, title: `${family} …`, machine: "", words: "" }];
  });
}
