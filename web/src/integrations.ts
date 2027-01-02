import type { Capabilities, MachineHeld, SharedSettings, VimsHost } from "./api";
import type { Repo } from "./factory";
import type { Field } from "./reviewDiff";

export const VIMS_DEFAULTS: VimsHost = { kind: "vims", login: "", vcpu_limit: 8 };

export function vimsSettings(host: SharedSettings["host"]): VimsHost {
  const set = host?.vims;
  return set ? { ...VIMS_DEFAULTS, ...set } : { ...VIMS_DEFAULTS };
}

export function vimsLimits(host: SharedSettings["host"]): string {
  const v = vimsSettings(host);
  return [`${v.vcpu_limit} vCPU`, ...(v.relay ? ["relay"] : [])].join(" · ");
}

export function vimsTexts(v: VimsHost) {
  return { login: v.login, vcpu_limit: String(v.vcpu_limit), relay: v.relay === true };
}
export type VimsTexts = ReturnType<typeof vimsTexts>;

export const vimsFields: (Field<VimsTexts> & { name: string; help: string; kind?: "switch" })[] = [
  { key: "login", label: "Vims login", name: "Login", help: "The one GitHub login Vims runs act as." },
  { key: "vcpu_limit", label: "Vims vCPU limit", name: "vCPU limit", help: "Vims's account quota: the vCPU every Vims project's running workspaces are counted against.", numeric: true },
  {
    key: "relay",
    label: "Vims relay",
    name: "Relay",
    help: "Marks new claims on Vims as relay runs, which build in a session you can open once relay sessions ship. While it is on, or a relay run has not ended, a machine on an older build cannot join. Turning it off marks new claims as headless again and lets relay runs finish.",
    kind: "switch",
    show: (v) => (v ? "on" : "off"),
  },
];

export interface Integration {
  id: string;
  label: string;
  intro: string;
  token: string;
  capability: keyof Capabilities;
  summary: (host: SharedSettings["host"]) => string;
  limits: (host: SharedSettings["host"]) => string;
  open: (workspace: string) => string;
  held: (held: MachineHeld) => boolean | null | undefined;
}

const entries = [
  {
    id: "vims",
    label: "Vims",
    intro: "The Vims account the factory builds on for every project whose Vims switch is on.",
    token: "vims",
    capability: "hosts",
    summary: (host) => {
      const v = vimsSettings(host);
      const login = v.login.trim() === "" ? [] : [v.login];
      return [...login, vimsLimits(host)].join(" · ");
    },
    limits: vimsLimits,
    open: (workspace) => `vims shell ${workspace}`,
    held: (held) => held.vims,
  },
] as const satisfies readonly Integration[];

export type IntegrationId = (typeof entries)[number]["id"];

type Registered = Integration & { id: IntegrationId };

export const integrations: readonly Registered[] = entries;

export const integrationOf = (id: string | undefined): Registered | undefined => integrations.find((i) => i.id === id);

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

export const onGithub = (url: string): boolean => githubRepo(url) !== undefined;
