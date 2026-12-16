import type { Limits, MachineHeld } from "./api";
import { rankedMachines, type MachineView } from "./fleet";
import { integrations } from "./integrations";
import { loginSpot } from "./landing";
import { isPaused } from "./machineApi";

export type Tone = "yes" | "no" | "warn" | "unknown" | "plain";

export interface Cell {
  text: string;
  tone: Tone;
  spot?: string;
}

export type Mark = "coordinator" | "offline" | "paused";

export interface Column {
  id: string;
  name: string;
  marks: Mark[];
}

export interface Line {
  label: string;
  held?: { count: number; of: number };
  cells: Cell[];
}

export interface Group {
  title: string;
  lines: Line[];
}

const unknown: Cell = { text: "unknown", tone: "unknown" };

function marks(m: MachineView): Mark[] {
  return [...(m.acting ? (["coordinator"] as const) : []), ...(m.status === "offline" ? (["offline"] as const) : []), ...(isPaused(m.limits) ? (["paused"] as const) : [])];
}

function version(m: MachineView): Cell {
  const v = m.sample?.version;
  if (!v) return unknown;
  const ready = m.sample?.update_ready;
  return ready ? { text: `${v} · ${ready} waiting`, tone: "warn", spot: "update" } : { text: v, tone: "plain" };
}

function limit(m: MachineView, read: (l: Limits) => string): Cell {
  return m.limits ? { text: read(m.limits), tone: "plain" } : { text: "none", tone: "no" };
}

function sessions(m: MachineView): Cell {
  return isPaused(m.limits) ? { text: "0 · paused", tone: "warn" } : limit(m, (l) => String(l.max_sessions));
}

function flag(value: boolean | null | undefined): Cell {
  if (typeof value !== "boolean") return unknown;
  return value ? { text: "Set", tone: "yes" } : { text: "Not set", tone: "no" };
}

function login(h: MachineHeld | undefined, name: string): Cell {
  if (!h) return unknown;
  const holds = h.logins.includes(name);
  if (h.default === name) return holds ? { text: "default", tone: "yes" } : { text: "default, no token", tone: "warn" };
  return holds ? { text: "held", tone: "yes" } : { text: "not held", tone: "no" };
}

const at = (spot: string, cells: Cell[]): Cell[] => cells.map((c) => ({ ...c, spot }));

const counted = (label: string, spot: string, cells: Cell[]): Line => ({ label, held: { count: cells.filter((c) => c.tone === "yes").length, of: cells.length }, cells: at(spot, cells) });

export function sideBySide(machines: readonly MachineView[], held: Record<string, MachineHeld>): { columns: Column[]; groups: Group[] } {
  const ordered = [...rankedMachines(machines), ...machines.filter((m) => m.rank === undefined)];
  const reports = ordered.map((m) => held[m.id]);
  const names = [...new Set(reports.flatMap((h) => (h ? [...h.logins, ...(h.default ? [h.default] : [])] : [])))].sort();
  return {
    columns: ordered.map((m) => ({ id: m.id, name: m.name, marks: marks(m) })),
    groups: [
      {
        title: "Machine",
        lines: [
          { label: "Version", cells: ordered.map(version) },
          { label: "Max sessions", cells: at("max_sessions", ordered.map(sessions)) },
          { label: "Max load per core", cells: at("max_load_per_core", ordered.map((m) => limit(m, (l) => String(l.max_load_per_core)))) },
          { label: "Min free disk (GB)", cells: at("min_free_disk_gb", ordered.map((m) => limit(m, (l) => String(l.min_free_disk / 1e9)))) },
        ],
      },
      { title: "GitHub logins", lines: names.map((name) => counted(name, loginSpot(name), reports.map((h) => login(h, name)))) },
      {
        title: "Keys",
        lines: [
          counted("Gateway key", "gateway", reports.map((h) => (h ? flag(h.gateway?.key) : unknown))),
          counted("Gateway management key", "gateway-management", reports.map((h) => (h ? flag(h.gateway?.management) : unknown))),
        ],
      },
      { title: "Integration tokens", lines: integrations.map((i) => counted(`${i.label} token`, i.token, reports.map((h) => (h ? flag(i.held(h)) : unknown)))) },
    ],
  };
}
