import { useCallback, useEffect, useMemo, useState } from "react";
import { post, refused } from "./api";

export interface GithubRepo {
  owner: string;
  name: string;
  default_branch: string;
  private: boolean;
  pushed_at: string | null;
}

export interface ListedRepo extends GithubRepo {
  login: string;
}

export type RepoConfig = { state: "present"; default_branch: string } | { state: "absent"; default_branch: string; setup_task: string } | { state: "empty" } | { state: "unknown" };

const github = (machine: string, route: string) => `/api/machines/${encodeURIComponent(machine)}/github/${route}`;

async function reposPage(machine: string, login: string, page: number, signal: AbortSignal): Promise<{ repos: GithubRepo[]; next: number | null }> {
  const { status, json } = await post(github(machine, "repos"), { login, page }, { signal });
  if (status !== 200) throw refused(status, json);
  return { repos: Array.isArray(json.repos) ? (json.repos as GithubRepo[]) : [], next: typeof json.next === "number" ? json.next : null };
}

export async function repoConfig(machine: string, { login, owner, name }: Pick<ListedRepo, "login" | "owner" | "name">): Promise<RepoConfig> {
  const { status, json } = await post(github(machine, "repo-config"), { login, owner, name });
  if (status !== 200) throw refused(status, json);
  return json as unknown as RepoConfig;
}

export const repoKey = ({ login, owner, name }: ListedRepo): string => `${login} ${owner}/${name}`;
export const fullName = ({ owner, name }: GithubRepo): string => `${owner}/${name}`;
export const repoUrl = (repo: GithubRepo): string => `https://github.com/${fullName(repo)}`;

const newestFirst = (a: ListedRepo, b: ListedRepo) => (Date.parse(b.pushed_at ?? "") || 0) - (Date.parse(a.pushed_at ?? "") || 0);

interface Read {
  repos: ListedRepo[];
  next: number | null;
  error?: string;
}

const unread: Read = { repos: [], next: 1 };

export interface RepoList {
  repos: ListedRepo[];
  loading: boolean;
  errors: string[];
  retry: () => void;
}

export function useGithubRepos(machine: string | undefined, logins: string[]): RepoList {
  const wanted = logins.join(" ");
  const [reads, setReads] = useState<Record<string, Read>>({});
  const [tries, setTries] = useState(0);
  const [starts] = useState(() => new Map<string, Read>());
  useEffect(() => {
    if (machine === undefined) return;
    const stop = new AbortController();
    const keep = (key: string, read: Read) => {
      starts.set(key, read);
      setReads(Object.fromEntries(starts));
    };
    const readOn = async (login: string) => {
      const key = `${machine} ${login}`;
      let read: Read = { ...(starts.get(key) ?? unread), error: undefined };
      keep(key, read);
      while (read.next !== null) {
        try {
          const page = await reposPage(machine, login, read.next, stop.signal);
          if (stop.signal.aborted) return;
          read = { repos: [...read.repos, ...page.repos.map((repo) => ({ ...repo, login }))], next: page.next };
          keep(key, read);
        } catch (error) {
          if (!stop.signal.aborted) keep(key, { ...read, error: error instanceof Error ? error.message : String(error) });
          return;
        }
      }
    };
    for (const login of wanted.split(" ").filter(Boolean)) void readOn(login);
    return () => stop.abort();
  }, [machine, wanted, tries, starts]);
  const retry = useCallback(() => setTries((n) => n + 1), []);
  return useMemo(() => {
    const mine = wanted.split(" ").filter(Boolean).map((login) => reads[`${machine} ${login}`] ?? unread);
    const byKey = new Map(mine.flatMap(({ repos }) => repos.map((repo) => [repoKey(repo), repo] as const)));
    return {
      repos: [...byKey.values()].sort(newestFirst),
      loading: mine.some(({ next, error }) => next !== null && error === undefined),
      errors: [...new Set(mine.flatMap(({ error }) => (error === undefined ? [] : [error])))],
      retry,
    };
  }, [machine, wanted, reads, retry]);
}
