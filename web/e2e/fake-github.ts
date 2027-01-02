import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";

const FACTORY_LABELS = ["proposed", "ready", "needs-info", "triage", "building", "pr-open", "stuck"].map((state) => `factory:${state}`);

export interface Comment {
  id: number;
  repo: string;
  number: number;
  login: string;
  body: string;
  created: string;
  updated: string;
}

export interface Thread extends Comment {
  path: string;
  line: number;
}

interface LabelEvent {
  added: boolean;
  label: string;
  login: string;
  at: string;
}

interface Issue {
  title: string;
  body: string;
  author: string;
  labels: Set<string>;
  assignees: Set<string>;
  events: LabelEvent[];
}

export interface Pull {
  repo: string;
  number: number;
  issue: number;
  head: string;
  author: string;
  draft: boolean;
  created: string;
}

export interface Answered {
  out: string;
  error?: string;
}

export type Git = (args: string[], cwd?: string) => Promise<string>;

const now = () => new Date().toISOString().replace(/\.\d+Z$/, "Z");
const RULESET = { id: 1, name: "main", target: "branch", enforcement: "active", current_user_can_bypass: "never" };
const said = (value: unknown): Answered => ({ out: JSON.stringify(value) });
const notFound: Answered = { out: "", error: "gh: Not Found (HTTP 404)\nHTTP 404: Not Found (https://api.github.com/)" };
const actor = (login: string) => ({ __typename: "User", login });
const unedited = { lastEditedAt: null, editor: null, userContentEdits: { totalCount: 0, nodes: [] } };

function values(args: string[], ...flags: string[]): string[] {
  return args.flatMap((arg, at) => (flags.includes(arg) ? [args[at + 1]] : []));
}

function field(args: string[], name: string): string | undefined {
  return values(args, "-f", "-F", "--field", "--raw-field")
    .find((pair) => pair.startsWith(`${name}=`))
    ?.slice(name.length + 1);
}

function unfilled(args: string[], out: string): boolean {
  const [fields] = values(args, "--json");
  if (!fields || !out) return false;
  const rows = [JSON.parse(out)].flat() as Record<string, unknown>[];
  return rows.some((row) => fields.split(",").some((field) => !(field in row)));
}

export class FakeGithub {
  readonly unknown: string[] = [];
  readonly comments: Comment[] = [];
  readonly threads: Thread[] = [];
  checksPass = false;
  private readonly issues = new Map<string, Issue>();
  private readonly pulls: Pull[] = [];
  private nextComment = 9000;

  constructor(
    private readonly logins: Record<string, string>,
    private readonly origin: (repo: string) => string,
    private readonly git: Git,
  ) {}

  addIssue(repo: string, number: number, title: string, body: string, author: string) {
    this.issues.set(`${repo}#${number}`, { title, body, author, labels: new Set(), assignees: new Set(), events: [] });
  }

  retitle(repo: string, number: number, title: string) {
    this.issues.get(`${repo}#${number}`)!.title = title;
  }

  label(repo: string, number: number, label: string, login: string, added = true) {
    const issue = this.issues.get(`${repo}#${number}`);
    if (!issue || issue.labels.has(label) === added) return;
    if (added) issue.labels.add(label);
    else issue.labels.delete(label);
    issue.events.push({ added, label, login, at: now() });
  }

  labels(repo: string, number: number): string[] {
    return [...(this.issues.get(`${repo}#${number}`)?.labels ?? [])];
  }

  issueBody(repo: string, number: number): string | undefined {
    return this.issues.get(`${repo}#${number}`)?.body;
  }

  openPull(pull: Omit<Pull, "created" | "draft">) {
    if (!this.pull(pull.repo, pull.number)) this.pulls.push({ ...pull, draft: true, created: now() });
  }

  pull(repo: string, number: number): Pull | undefined {
    return this.pulls.find((pull) => pull.repo === repo && pull.number === number);
  }

  commentsOn(repo: string, number: number): Comment[] {
    return this.comments.filter((comment) => comment.repo === repo && comment.number === number);
  }

  comment(repo: string, number: number, login: string, body: string): Comment {
    const comment = { id: ++this.nextComment, repo, number, login, body, created: now(), updated: now() };
    this.comments.push(comment);
    return comment;
  }

  commentUrl({ repo, number, id }: Comment): string {
    return `https://github.com/${repo}/pull/${number}#issuecomment-${id}`;
  }

  async tip(repo: string, branch: string): Promise<string | undefined> {
    try {
      return (await this.git(["--git-dir", this.origin(repo), "rev-parse", "--verify", "-q", `refs/heads/${branch}`])).trim();
    } catch {
      return undefined;
    }
  }

  private issueJson(repo: string, number: number, issue: Issue) {
    return {
      number,
      title: issue.title,
      body: issue.body,
      url: `https://github.com/${repo}/issues/${number}`,
      labels: [...issue.labels].map((name) => ({ name })),
      assignees: [...issue.assignees].map((login) => ({ login })),
      state: "OPEN",
      author: { login: issue.author },
    };
  }

  private async pullJson(pull: Pull) {
    const oid = await this.tip(pull.repo, pull.head);
    return (
      oid && {
        number: pull.number,
        url: `https://github.com/${pull.repo}/pull/${pull.number}`,
        isDraft: pull.draft,
        state: "OPEN",
        headRefName: pull.head,
        baseRefName: "main",
        isCrossRepository: false,
        headRefOid: oid,
        mergeable: "MERGEABLE",
        mergeStateStatus: "CLEAN",
        createdAt: pull.created,
        author: actor(pull.author),
        title: this.issues.get(`${pull.repo}#${pull.issue}`)?.title ?? "",
        body: `Closes #${pull.issue}`,
      }
    );
  }

  private async pullsJson(repo: string, wanted: (pull: Pull) => boolean) {
    const found = await Promise.all(this.pulls.filter((pull) => pull.repo === repo && wanted(pull)).map((pull) => this.pullJson(pull)));
    return found.filter(Boolean);
  }

  private async pullAt(repo: string, sha: string): Promise<Pull | undefined> {
    for (const pull of this.pulls) if (pull.repo === repo && (await this.tip(repo, pull.head)) === sha) return pull;
    return undefined;
  }

  private async runJson({ repo, number, head }: Pull) {
    return {
      event: "pull_request",
      head_sha: await this.tip(repo, head),
      head_branch: head,
      head_repository: { full_name: repo },
      pull_requests: [{ number, base: { ref: "main" } }],
    };
  }

  private async restPullJson(pull: Pull) {
    return {
      number: pull.number,
      title: this.issues.get(`${pull.repo}#${pull.issue}`)?.title ?? "",
      user: { login: pull.author, type: "User" },
      state: "open",
      draft: pull.draft,
      merged: false,
      merged_by: null,
      merge_commit_sha: null,
      mergeable: null,
      head: { ref: pull.head, sha: await this.tip(pull.repo, pull.head), repo: { full_name: pull.repo } },
      base: { ref: "main" },
    };
  }

  private async filesJson({ repo, head }: Pull) {
    const changed = await this.git(["--git-dir", this.origin(repo), "diff", "--numstat", `refs/heads/main...refs/heads/${head}`]);
    return changed
      .split("\n")
      .filter(Boolean)
      .map((line) => line.split("\t"))
      .map(([additions, deletions, filename]) => ({ filename, additions: Number(additions), deletions: Number(deletions) }));
  }

  async answer(args: string[], token: string): Promise<Answered> {
    const login = this.logins[token] ?? "nobody";
    const answered = await this.known(args, login);
    if (answered && !unfilled(args, answered.out)) return answered;
    this.unknown.push(args.join(" "));
    return { out: "", error: "the fake GitHub does not know this call" };
  }

  private async known(args: string[], login: string): Promise<Answered | undefined> {
    const [noun, verb, third] = args;
    if (noun === "api") return verb === "graphql" ? this.graphql(args) : this.rest(args, login);
    const [repo] = values(args, "--repo", "-R");
    const number = Number(third);
    if (noun === "label" && verb === "create") return { out: "" };
    if (noun === "issue" && verb === "list") {
      const wanted = values(args, "--label");
      const rows = [...this.issues].filter(([key, issue]) => key.startsWith(`${repo}#`) && wanted.every((label) => issue.labels.has(label)));
      return said(rows.map(([key, issue]) => this.issueJson(repo, Number(key.split("#")[1]), issue)));
    }
    if ((noun === "issue" || noun === "pr") && verb === "comment") {
      this.comment(repo, number, login, values(args, "--body")[0] ?? "");
      return { out: "" };
    }
    if (noun === "issue") {
      const issue = this.issues.get(`${repo}#${number}`);
      if (!issue) return { out: "", error: "GraphQL: Could not resolve to an Issue" };
      if (verb === "view") return said(this.issueJson(repo, number, issue));
      if (verb !== "edit") return undefined;
      for (const label of values(args, "--add-label")) this.label(repo, number, label, login);
      for (const label of values(args, "--remove-label")) this.label(repo, number, label, login, false);
      for (const who of values(args, "--add-assignee")) issue.assignees.add(who);
      for (const who of values(args, "--remove-assignee")) issue.assignees.delete(who);
      return { out: "" };
    }
    if (noun !== "pr") return undefined;
    if (verb === "list") {
      const [head] = values(args, "--head");
      return said(await this.pullsJson(repo, (pull) => head === undefined || pull.head === head));
    }
    const pull = this.pull(repo, number);
    if (!pull) return { out: "", error: `GraphQL: Could not resolve to a PullRequest with the number of ${number}.` };
    if (verb === "ready") {
      pull.draft = args.includes("--undo");
      return { out: "" };
    }
    if (verb === "view") return said(await this.pullJson(pull));
    return undefined;
  }

  private async rest(args: string[], login: string): Promise<Answered | undefined> {
    const target = args.find((arg) => arg.startsWith("repos/"));
    const [, repo, rest = ""] = /^repos\/([^/]+\/[^/?]+)\/?(.*)$/.exec(target ?? "") ?? [];
    if (!repo) return undefined;
    const [where, query = ""] = rest.split("?");
    const method = values(args, "-X", "--method")[0] ?? "GET";
    const comments = /^issues\/(\d+)\/comments$/.exec(where);
    if (method === "POST" && comments) {
      const comment = this.comment(repo, Number(comments[1]), login, field(args, "body") ?? "");
      return { out: values(args, "--jq")[0] === ".html_url" ? this.commentUrl(comment) : String(comment.id) };
    }
    const edited = /^issues\/comments\/(\d+)$/.exec(where);
    if (method === "PATCH" && edited) {
      const comment = this.comments.find(({ id }) => id === Number(edited[1]));
      if (!comment) return notFound;
      Object.assign(comment, { body: field(args, "body") ?? "", updated: now() });
      return { out: "" };
    }
    const threads = /^pulls\/(\d+)\/comments$/.exec(where);
    if (method === "POST" && threads) {
      const at = { path: field(args, "path") ?? "", line: Number(field(args, "line")) };
      const thread = { id: ++this.nextComment, repo, number: Number(threads[1]), login, body: field(args, "body") ?? "", created: now(), updated: now(), ...at };
      this.threads.push(thread);
      return { out: String(thread.id) };
    }
    const retold = /^pulls\/comments\/(\d+)$/.exec(where);
    if (method === "PATCH" && retold) {
      const thread = this.threads.find(({ id }) => id === Number(retold[1]));
      if (!thread) return notFound;
      Object.assign(thread, { body: field(args, "body") ?? "", updated: now() });
      return { out: String(thread.id) };
    }
    if (method !== "GET") return undefined;
    if (where === "") return said({ default_branch: "main" });
    if (where === "labels") return said(FACTORY_LABELS.map((name) => ({ name })));
    if (comments) {
      return said(
        this.commentsOn(repo, Number(comments[1])).map(({ id, login: by, body, created, updated }) => ({
          id,
          node_id: `IC_${id}`,
          user: { login: by, type: "User" },
          body,
          created_at: created,
          updated_at: updated,
        })),
      );
    }
    if (threads) {
      const rows = this.threads.filter((thread) => thread.repo === repo && thread.number === Number(threads[1]));
      return said(rows.map(({ id, login: by, body, path, line }) => ({ id, in_reply_to_id: null, user: { login: by, type: "User" }, body, path, line })));
    }
    const checked = /^commits\/([^/]+)\/check-runs$/.exec(where);
    if (checked && this.checksPass && query.includes("app_id=")) {
      const pull = await this.pullAt(repo, checked[1]);
      const page = `https://github.com/${repo}/actions/runs/${pull?.number}/job/1`;
      return said(pull ? [{ name: "check", status: "completed", conclusion: "success", html_url: page, app_id: 15368 }] : []);
    }
    if (checked || /^issues\/\d+\/dependencies\/blocked_by$/.test(where)) return said([]);
    if (where === "actions/runs" || where === "git/matching-refs/heads/foundry-queue" || /^issues\/\d+\/labels$/.test(where)) return said([]);
    const ran = /^actions\/runs\/(\d+)$/.exec(where);
    const read = /^pulls\/(\d+)(\/files)?$/.exec(where);
    const pull = this.pull(repo, Number((ran ?? read)?.[1]));
    if (pull && ran) return said(await this.runJson(pull));
    if (pull && read && !read[2] && values(args, "--jq")[0] === ".head.sha") return { out: (await this.tip(repo, pull.head)) ?? "" };
    if (pull && read) return said(read[2] ? await this.filesJson(pull) : await this.restPullJson(pull));
    const issue = /^issues\/(\d+)$/.exec(where);
    if (issue) return this.issues.has(`${repo}#${issue[1]}`) ? said({ number: Number(issue[1]), state: "open" }) : notFound;
    const branch = /^git\/ref\/heads\/(.+)$/.exec(where);
    if (branch) {
      const sha = await this.tip(repo, decodeURIComponent(branch[1]));
      return sha ? said({ object: { sha, type: "commit" } }) : notFound;
    }
    if (/^rules\/branches\/[^/]+$/.test(where)) {
      return said([
        {
          type: "required_status_checks",
          ruleset_source_type: "Repository",
          ruleset_source: repo,
          ruleset_id: RULESET.id,
          parameters: { strict_required_status_checks_policy: false, do_not_enforce_on_create: false, required_status_checks: [{ context: "check" }] },
        },
      ]);
    }
    if (where === `rulesets/${RULESET.id}`) return said({ ...RULESET, source_type: "Repository", source: repo });
    const file = /^contents\/(.+)$/.exec(where);
    if (file) {
      const ref = new URLSearchParams(query).get("ref") ?? "main";
      try {
        const text = await this.git(["--git-dir", this.origin(repo), "show", `${ref}:${decodeURIComponent(file[1])}`]);
        return said({ type: "file", size: Buffer.byteLength(text), encoding: "base64", content: Buffer.from(text).toString("base64") });
      } catch {
        return notFound;
      }
    }
    return undefined;
  }

  private async graphql(args: string[]): Promise<Answered | undefined> {
    const query = field(args, "query") ?? "";
    if (query.includes("search(type: ISSUE")) {
      const asked = field(args, "q") ?? "";
      const [, repo] = /repo:(\S+)/.exec(asked) ?? [];
      const [, wanted = ""] = /label:(\S+)/.exec(asked) ?? [];
      const labels = wanted.replaceAll('"', "").split(",");
      const nodes = [...this.issues]
        .filter(([key, issue]) => key.startsWith(`${repo}#`) && labels.some((label) => issue.labels.has(label)))
        .map(([key, issue]) => ({
          number: Number(key.split("#")[1]),
          title: issue.title,
          body: issue.body,
          updatedAt: now(),
          author: { login: issue.author },
          assignees: { nodes: [...issue.assignees].map((login) => ({ login })) },
          labels: { nodes: [...issue.labels].map((name) => ({ name })) },
        }));
      return said({
        data: {
          search: { pageInfo: { hasNextPage: false, endCursor: null }, nodes },
          rateLimit: { cost: 1, remaining: 4999, limit: 5000, resetAt: "2099-01-01T00:00:00Z" },
        },
      });
    }
    if (query.includes("nodes(ids:")) return said({ data: { nodes: [] } });
    const repo = `${field(args, "owner")}/${field(args, "name") ?? field(args, "repo")}`;
    const number = Number(field(args, "number"));
    if (query.includes("closedByPullRequestsReferences")) {
      const nodes = await this.pullsJson(repo, (pull) => pull.issue === number);
      return said({ data: { repository: { issue: { closedByPullRequestsReferences: { nodes } } } } });
    }
    if (query.includes("pullRequests(headRefName:")) {
      const asked = [...query.matchAll(/(p\d+): pullRequest\(number: (\d+)\)/g)].map(([, alias, pr]) => [alias, { number: Number(pr), state: "OPEN", mergedAt: null }]);
      const heads = [...query.matchAll(/(b\d+): pullRequests\(/g)].map(([, alias]) => [alias, { totalCount: 0, nodes: [] }]);
      return said({ data: { repository: { issue: unedited, ...Object.fromEntries([...asked, ...heads]) } } });
    }
    const listed = ["reviewThreads", "latestOpinionatedReviews"].find((name) => query.includes(`${name}(`));
    if (listed) return said({ data: { repository: { pullRequest: { [listed]: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } } });
    if (query.includes("associatedPullRequests")) {
      const headRef = { associatedPullRequests: { nodes: [{ number }] } };
      return said({ data: { repository: { pullRequest: { headRefName: this.pull(repo, number)?.head, timelineItems: { nodes: [] }, headRef } } } });
    }
    if (query.includes("pullRequest(number:")) {
      const nodes = this.commentsOn(repo, number).map(({ id, login, body, created }) => ({
        fullDatabaseId: String(id),
        body,
        createdAt: created,
        author: actor(login),
        ...unedited,
      }));
      return said({
        data: {
          repository: {
            pullRequest: {
              reviews: { totalCount: 0, pageInfo: { startCursor: null }, nodes: [] },
              comments: { totalCount: nodes.length, pageInfo: { startCursor: null }, nodes },
            },
          },
        },
      });
    }
    const issue = this.issues.get(`${repo}#${number}`);
    if (!issue) return undefined;
    if (query.includes("timelineItems")) {
      const nodes = issue.events.map(({ added, label, login, at }) => ({
        __typename: added ? "LabeledEvent" : "UnlabeledEvent",
        createdAt: at,
        actor: actor(login),
        label: { name: label },
      }));
      return said({ data: { repository: { issue: { timelineItems: { totalCount: nodes.length, nodes }, ...unedited } } } });
    }
    if (query.includes("issue(number:")) return said({ data: { repository: { issue: { body: issue.body, ...unedited } } } });
    return undefined;
  }
}

export type Handler = (sent: Record<string, unknown>) => Promise<unknown>;

export async function serve(handlers: Record<string, Handler>): Promise<{ url: string; server: Server }> {
  const server = createServer((request, response) => {
    const chunks: Buffer[] = [];
    request.on("data", (chunk: Buffer) => chunks.push(chunk));
    request.on("end", () => {
      void (async () => {
        const handler = handlers[request.url ?? ""];
        try {
          const sent = JSON.parse(Buffer.concat(chunks).toString("utf8")) as Record<string, unknown>;
          const body = JSON.stringify((await handler(sent)) ?? null);
          response.writeHead(200, { "content-type": "application/json" }).end(body);
        } catch (error) {
          response.writeHead(500).end(String(error));
        }
      })();
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, server };
}
