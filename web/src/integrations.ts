import type { SharedSettings, VimsHost } from "./api";

/** The protocol from which a host's fleet settings and token are known (the daemon's `HOSTS_SINCE`). */
export const HOSTS_SINCE = 8;

/** The `host:vims` values while none are set. */
export const VIMS_DEFAULTS: VimsHost = { kind: "vims", owners: ["Trilogy-Care"], login: "tomkaczocha", vcpu_limit: 8 };

/** The `host:vims` settings the page shows: those set, or the defaults. */
export function vimsSettings(host: SharedSettings["host"]): VimsHost {
  const set = host?.vims;
  return set ? { ...VIMS_DEFAULTS, ...set } : { ...VIMS_DEFAULTS, owners: [...VIMS_DEFAULTS.owners] };
}

/** One host the Integrations category lists. Adding a host adds one entry to `integrations`. */
export interface Integration {
  /** Its page is `/settings/integrations/$id`. */
  id: string;
  label: string;
  /** The secret name its token is stored under on a machine. */
  token: string;
  /** The protocol a machine's link must speak to take the token. */
  since: number;
  /** What the nav shows under its name, from the shared settings' host section. */
  summary: (host: SharedSettings["host"]) => string;
}

/** The integrations, in the order the nav lists them. */
export const integrations: Integration[] = [
  {
    id: "vims",
    label: "Vims",
    token: "vims",
    since: HOSTS_SINCE,
    summary: (host) => {
      const v = vimsSettings(host);
      return [v.owners.join(", "), v.login, `${v.vcpu_limit} vCPU`].join(" · ");
    },
  },
];

/** The integration `id` names, if it is one. */
export const integrationOf = (id: string | undefined): Integration | undefined => integrations.find((i) => i.id === id);

/** The GitHub owner a project's repo URL names (https, with any user or hidden password ignored, or ssh), when it is a GitHub one. */
export function repoOwner(url: string): string | undefined {
  const match = /^(?:https:\/\/(?:[^@/]*@)?github\.com\/|(?:ssh:\/\/)?git@github\.com[:/])([^/]+)\/[^/]+$/.exec(url.trim());
  return match?.[1];
}
