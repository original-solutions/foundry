import type { Capabilities, MachineHeld, SharedSettings, VimsHost } from "./api";
import type { Repo } from "./factory";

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
  /** The capability a machine's link must have to take the token. */
  capability: keyof Capabilities;
  /** What the nav shows under its name, from the shared settings' host section. */
  summary: (host: SharedSettings["host"]) => string;
  /** The command that opens a run's workspace on the host, which has no terminal in Foundry. */
  open: (workspace: string) => string;
  /** Whether a machine holds the host's token, as its held record reports it: missing or null from a peer built before it was reported. */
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
      return [v.owners.join(", "), v.login, `${v.vcpu_limit} vCPU`].join(" · ");
    },
    open: (workspace) => `vims shell ${workspace}`,
    held: (held) => held.vims,
  },
] as const satisfies readonly Integration[];

/** The id of each integration listed: a page for each is a compile error to leave out. */
export type IntegrationId = (typeof entries)[number]["id"];

/** The integrations, in the order the nav lists them. */
export const integrations: readonly Integration[] = entries;

/** The integration `id` names, if it is one. */
export const integrationOf = (id: string | undefined): Integration | undefined => integrations.find((i) => i.id === id);

/** Whether a name part passes the daemon's `plain` check: not empty, not led by `-` or `.`, and ASCII letters, digits, `-`, `_` and `.`. */
const plain = (part: string): boolean => /^[A-Za-z0-9_][A-Za-z0-9_.-]*$/.test(part);

/**
 * The GitHub owner and name a project's repo URL names, read as the daemon's `github_repo` reads it: one of
 * `https://github.com/`, `git@github.com:` and `ssh://git@github.com/`, then `owner/name` with an
 * optional trailing `/` and then an optional `.git`; no user info, nothing trimmed. `undefined`
 * for any other. It runs the daemon's own cases (`github_repo_cases.json`), so the two cannot drift.
 */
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

/** The GitHub owner a project's repo URL names, by `githubRepo`. */
export const repoOwner = (url: string): string | undefined => githubRepo(url)?.owner;
