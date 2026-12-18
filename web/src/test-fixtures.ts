import type { AnyRecord, FactoryStatus, FactoryWaiting, HeldUp, LiveRun, SessionState, SharedSettings, TerminalState } from "./api";

export const ME = "machine-1";
export const OTHER = "machine-2";

export function workspace(owner: string, id: string, name: string, extra: { project?: string; deleted?: boolean; version?: number; setup?: string | null } = {}): AnyRecord {
  return {
    kind: "workspace",
    owner,
    version: extra.version ?? 1,
    deleted: extra.deleted ?? false,
    body: { id, project: extra.project ?? "p1", name, branch: name.replace(/ /g, "-"), base: "main", setup: extra.setup ?? null },
  };
}

export function terminal(
  owner: string,
  id: string,
  workspaceId: string,
  state: TerminalState = "running",
  extra: { exit_code?: number | null; deleted?: boolean; version?: number } = {},
): AnyRecord {
  return {
    kind: "terminal",
    owner,
    version: extra.version ?? 1,
    deleted: extra.deleted ?? false,
    body: { id, workspace: workspaceId, state, exit_code: extra.exit_code ?? null },
  };
}

export function session(
  owner: string,
  id: string,
  workspaceId: string,
  terminalId: string,
  state: SessionState = "idle",
  extra: { model?: string; deleted?: boolean; version?: number; name?: string; since?: number } = {},
): AnyRecord {
  return {
    kind: "session",
    owner,
    version: extra.version ?? 1,
    deleted: extra.deleted ?? false,
    body: { id, workspace: workspaceId, terminal: terminalId, model: extra.model ?? "opus", state, name: extra.name ?? null, since: extra.since ?? null },
  };
}

export function sample(owner: string, version: number, extra: { load?: number; mem?: number; disk?: number; sessions?: number } = {}): AnyRecord {
  return {
    kind: "machine_sample",
    owner,
    version,
    deleted: false,
    body: {
      load_per_core: extra.load ?? 0.42,
      free_memory: extra.mem ?? 12_300_000_000,
      free_disk: extra.disk ?? 120_500_000_000,
      sessions: extra.sessions ?? 4,
      update_refused: null,
      version: null,
      update_ready: null,
    },
  };
}

export function settings(extra: Partial<SharedSettings> = {}): SharedSettings {
  return {
    seq: 1,
    machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }],
    priority: [ME],
    projects: [{ id: "p1", name: "demo", repo: "/tmp/demo.git" }],
    limits: {},
    stamps: {},
    seen: {},
    overwritten: {},
    numbered: {},
    ...extra,
  };
}

export function onCommit(owner: string, id: string, name: string): AnyRecord {
  const record = workspace(owner, id, name);
  if (record.kind === "workspace") record.body = { ...record.body, branch: "", base: "fedcba9876543210fedcba9876543210fedcba98" };
  return record;
}

export function factoryStatus(
  project: string,
  live: Record<string, string[]>,
  held: Record<string, { kind: HeldUp["kind"]; workspaces?: string[]; reason?: string }> = {},
): Record<string, FactoryStatus> {
  return {
    [project]: {
      project,
      pass: 1,
      holds: true,
      generation: 1,
      not_holding: null,
      idle: null,
      owner_ignored: false,
      ready: [],
      feedback_waiting: [],
      runs: Object.entries(live).map(([run, workspaces]) => ({ run, title: "t", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 3, workspaces, sessions: [], holds_slot: false, holds_gate: false, relaunching: false })),
      held_up: Object.entries(held).map(([run, h]) => ({ run, kind: h.kind, reason: h.reason ?? "why", workspaces: h.workspaces ?? [], pr_url: null, sessions: [], retryable: false, approved_at: null, machine: null })),
      gate_infra: [],
      finished: [],
      foreign: [],
      credential: null,
    },
  };
}

export function factoryStatuses(held: HeldUp["kind"] = "stuck"): Record<string, FactoryStatus> {
  return factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] }, { "original-solutions__foundry__170__1": { kind: held, workspaces: ["w2"] } });
}

export function liveRun(extra: Partial<LiveRun> = {}): LiveRun {
  return { run: "a__b__1__1", title: "t", step: "building", machine: ME, gate_retries_used: 0, minutes_used: 0, workspaces: [], sessions: [], holds_slot: false, holds_gate: false, relaunching: false, ...extra };
}

export function heldUp(extra: Partial<HeldUp> = {}): HeldUp {
  return { run: "a__b__1__1", kind: "stuck", reason: "why", workspaces: [], pr_url: null, sessions: [], retryable: false, approved_at: null, machine: null, ...extra };
}

export function waitingIssue(extra: Partial<FactoryWaiting> = {}): FactoryWaiting {
  return { issue: 1, title: "t", reason: "r", run: null, ...extra };
}

export type FolderTree = { [name: string]: string | FolderTree };

export interface Disk {
  permission: PermissionState;
  asked: { folder: string; mode: string | undefined }[];
  opened: number;
  closing?: Promise<void>;
  failWrite?: Error;
  failClose?: Error;
}

export const drive = (extra: Partial<Disk> = {}): Disk => ({ permission: "granted", asked: [], opened: 0, ...extra });

const encoder = new TextEncoder();

function diskFile(name: string, parent: FolderTree, disk: Disk) {
  const bytes = () => encoder.encode(parent[name] as string);
  return {
    kind: "file" as const,
    name,
    getFile: async () => ({ size: bytes().length, text: async () => new TextDecoder().decode(bytes()) }),
    createWritable: async ({ keepExistingData = false }: { keepExistingData?: boolean } = {}) => {
      disk.opened += 1;
      let buffer = keepExistingData ? bytes() : new Uint8Array();
      let at = 0;
      return {
        abort: async () => {},
        seek: async (position: number) => {
          at = position;
        },
        write: async (data: string) => {
          if (disk.failWrite) throw disk.failWrite;
          const chunk = encoder.encode(data);
          const next = new Uint8Array(Math.max(buffer.length, at + chunk.length));
          next.set(buffer);
          next.set(chunk, at);
          buffer = next;
          at += chunk.length;
        },
        close: async () => {
          await disk.closing;
          if (disk.failClose) throw disk.failClose;
          parent[name] = new TextDecoder("utf-8", { ignoreBOM: true }).decode(buffer);
        },
      };
    },
  };
}

export function folder(name: string, tree: FolderTree, disk: Disk): FileSystemDirectoryHandle {
  const missing = (n: string) => new DOMException(`${n} was not found`, "NotFoundError");
  return {
    kind: "directory",
    name,
    tree,
    requestPermission: async ({ mode }: { mode?: string } = {}) => {
      disk.asked.push({ folder: name, mode });
      return disk.permission;
    },
    isSameEntry: async (other: { tree?: FolderTree }) => other.tree === tree,
    values: async function* () {
      for (const [n, v] of Object.entries(tree)) yield typeof v === "string" ? diskFile(n, tree, disk) : folder(n, v, disk);
    },
    getDirectoryHandle: async (n: string, { create = false }: { create?: boolean } = {}) => {
      if (tree[n] === undefined && create) tree[n] = {};
      const v = tree[n];
      if (v === undefined) throw missing(n);
      if (typeof v === "string") throw new DOMException(`${n} is a file`, "TypeMismatchError");
      return folder(n, v, disk);
    },
    getFileHandle: async (n: string, { create = false }: { create?: boolean } = {}) => {
      if (tree[n] === undefined && create) tree[n] = "";
      const v = tree[n];
      if (v === undefined) throw missing(n);
      if (typeof v !== "string") throw new DOMException(`${n} is a folder`, "TypeMismatchError");
      return diskFile(n, tree, disk);
    },
  } as unknown as FileSystemDirectoryHandle;
}
