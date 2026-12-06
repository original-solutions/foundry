import type { Capabilities, MachineHeld, SharedSettings, VimsHost } from "./api";
import type { Repo } from "./factory";

export const VIMS_DEFAULTS: VimsHost = { kind: "vims", owners: [], login: "", vcpu_limit: 8 };

export function vimsSettings(host: SharedSettings["host"]): VimsHost {
  const set = host?.vims;
  return set ? { ...VIMS_DEFAULTS, ...set } : { ...VIMS_DEFAULTS, owners: [...VIMS_DEFAULTS.owners] };
}

export interface Integration {
  id: string;
  label: string;
  token: string;
  capability: keyof Capabilities;
  summary: (host: SharedSettings["host"]) => string;
  open: (workspace: string) => string;
  held: (held: MachineHeld) => boolean | null | undefined;
}

const entries = [
  {
    id: "vims",
    label: "Vims",
    token: "vims",
    capability: "hosts",
    summary: (host) => {
      const v = vimsSettings(host);
      const owners = v.owners.length > 0 ? v.owners.join(", ") : "no owners";
      const login = v.login.trim() === "" ? [] : [v.login];
      return [owners, ...login, `${v.vcpu_limit} vCPU`, ...(v.relay ? ["relay"] : [])].join(" · ");
    },
    open: (workspace) => `vims shell ${workspace}`,
    held: (held) => held.vims,
  },
] as const satisfies readonly Integration[];

export type IntegrationId = (typeof entries)[number]["id"];

export const integrations: readonly Integration[] = entries;

export const integrationOf = (id: string | undefined): Integration | undefined => integrations.find((i) => i.id === id);

const plain = (part: string): boolean => /^[A-Za-z0-9_][A-Za-z0-9_.-]*$/.test(part);

export function githubRepo(url: string): Repo | undefined {
  const prefix = ["https://github.com/", "git@github.com:", "ssh://git@github.com/"].find((p) => url.startsWith(p));
  if (prefix === undefined) return undefined;
  let rest = url.slice(prefix.length);
  if (rest.endsWith("/")) rest = rest.slice(0, -1);
  if (rest.endsWith(".git")) rest = rest.slice(0, -4);
  const slash = rest.indexOf("/");
  if (slash < 0) return undefined;
  const owner = rest.slice(0, slash);
  const repo = rest.slice(slash + 1);
  return plain(owner) && plain(repo) ? { owner, repo } : undefined;
}

export const repoOwner = (url: string): string | undefined => githubRepo(url)?.owner;
