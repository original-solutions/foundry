import { useQueries, useQueryClient, type UseQueryResult } from "@tanstack/react-query";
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

export async function repoConfig(machine: string, { login, owner, name }: Pick<ListedRepo, "login" | "owner" | "name">, signal?: AbortSignal): Promise<RepoConfig> {
  const { status, json } = await post(github(machine, "repo-config"), { login, owner, name }, { signal });
  if (status !== 200) throw refused(status, json);
  const known = json.state === "present" || json.state === "empty" || (json.state === "absent" && typeof json.setup_task === "string");
  return known ? (json as unknown as RepoConfig) : { state: "unknown" };
}

export const repoKey = ({ login, owner, name }: ListedRepo): string => `${login} ${owner}/${name}`;
export const fullName = ({ owner, name }: GithubRepo): string => `${owner}/${name}`;
export const repoUrl = (repo: GithubRepo): string => `https://github.com/${fullName(repo)}`;

const newestFirst = (a: ListedRepo, b: ListedRepo) => (Date.parse(b.pushed_at ?? "") || 0) - (Date.parse(a.pushed_at ?? "") || 0);

interface Page {
  repos: ListedRepo[];
  next: number | null;
}

interface Listing {
  repos: ListedRepo[];
  loading: boolean;
  errors: string[];
}

export interface RepoList extends Listing {
  retry: () => void;
}

const KEPT = 5 * 60_000;

const pageKey = (machine: string, login: string, page: number) => ["github-repos", machine, login, page];

const pageQuery = (machine: string, login: string, page: number) => ({
  queryKey: pageKey(machine, login, page),
  queryFn: async ({ signal }: { signal: AbortSignal }): Promise<Page> => {
    const { repos, next } = await reposPage(machine, login, page, signal);
    return { repos: repos.map((repo) => ({ ...repo, login })), next };
  },
  retry: false,
  staleTime: KEPT,
  gcTime: KEPT,
});

function together(pages: UseQueryResult<Page>[]): Listing {
  const byKey = new Map(pages.flatMap(({ data }) => (data?.repos ?? []).map((repo) => [repoKey(repo), repo] as const)));
  return {
    repos: [...byKey.values()].sort(newestFirst),
    loading: pages.some(({ isPending }) => isPending),
    errors: [...new Set(pages.flatMap(({ data, error }) => (data === undefined && error ? [error.message] : [])))],
  };
}

export function useGithubRepos(machine: string | undefined, logins: string[]): RepoList {
  const client = useQueryClient();
  const pagesOf = (login: string) => {
    const pages: number[] = [];
    for (let page: number | null = 1; machine !== undefined && page !== null && !pages.includes(page); ) {
      pages.push(page);
      page = client.getQueryData<Page>(pageKey(machine, login, page))?.next ?? null;
    }
    return pages;
  };
  const queries = logins.flatMap((login) => pagesOf(login).map((page) => pageQuery(machine!, login, page)));
  const list = useQueries({ queries, combine: together });
  const retry = () => void client.refetchQueries({ queryKey: ["github-repos", machine], type: "active", predicate: ({ state }) => state.data === undefined && state.status === "error" });
  return { ...list, loading: list.loading || (machine === undefined && logins.length > 0), retry };
}
