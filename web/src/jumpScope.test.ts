import { describe, expect, it } from "vitest";
import { fleet } from "./fleet";
import type { FlowCard } from "./flow/place";
import { destinations, foundRows, search, settingRows, type Command, type Destination } from "./jump";
import { inScope, scopeCounts } from "./jumpScope";
import type { AnyRecord } from "./api";
import type { Setting } from "./settingSpots";
import { ME, sample, session, settings, terminal, workspace } from "./test-fixtures";

const since = Date.now() - 2 * 86_400_000;
const talked = (id: string, t: string, name: string): AnyRecord => {
  const r = session(ME, id, "w1", t, "failed", { since, name });
  return { ...r, body: { ...r.body, conversation: `c-${id}` } } as AnyRecord;
};
const machines = fleet(
  [
    sample(ME, 1),
    workspace(ME, "w1", "fix login"),
    terminal(ME, "t1", "w1", "running"),
    session(ME, "s1", "w1", "t1", "working", { model: "sonnet" }),
    terminal(ME, "t2", "w1", "running"),
    terminal(ME, "t5", "w1", "exited", { deleted: true }),
    talked("s5", "t5", "login spike"),
  ],
  settings(),
  {},
  [ME],
  undefined,
  { now: Date.now() },
);
const login: Setting = { label: "Claude login", where: "Accounts", help: "", href: "/settings/accounts#login", words: "Claude login Accounts" };
const commands: Command[] = [
  { key: "flow", title: "Flow", group: "Go to", about: "The board", run: () => {} },
  { key: "new", title: "New task", group: "Do", about: "Give Claude a task", run: () => {} },
];
const card = (extra: Partial<FlowCard>): FlowCard => ({ key: "k", kind: "run", column: "building", project: "p1", title: "login is slow", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });
const cards = [card({ key: "a", issue: 12 }), card({ key: "b", issue: 14, project: "p2", title: "pay twice" })];
const flow = { cards, projects: [{ id: "p1", name: "demo", repo: "" }, { id: "p2", name: "other", repo: "" }], headings: { need: "Need you", next: "Up next", building: "Building", gate: "Gate", merge: "Ready for merge" } };
const all: Destination[] = [...destinations(machines, commands, flow), ...settingRows([login])];
const github = foundRows([{ project: "p1", number: 99, title: "login on GitHub", url: "u", kind: "issue", state: "closed" }], flow.projects);

const titles = (rows: Destination[]) => rows.map((d) => d.title);

describe("inScope", () => {
  it("keeps every row under All", () => {
    const found = search(all, "login", { found: github });
    expect(inScope(found, all, "all", "login")).toEqual(found);
  });

  it("keeps only live sessions and shells under Sessions, only ended ones under Ended", () => {
    const found = search(all, "", {});
    expect(titles(inScope(found, all, "sessions", ""))).toEqual(["fix login / sonnet", "fix login / shell"]);
    expect(titles(inScope(found, all, "ended", ""))).toEqual(["login spike"]);
  });

  it("keeps views, actions, settings, new shells and archives under Actions", () => {
    const found = search(all, "", {});
    expect(titles(inScope(found, all, "actions", ""))).toEqual(["Flow", "New task", "New shell in fix login"]);
  });

  it("keeps Flow cards and GitHub rows under Issues once something is typed", () => {
    const found = search(all, "login", { found: github });
    expect(titles(inScope(found, all, "issues", "login"))).toEqual(["#12 login is slow", "#99 login on GitHub"]);
  });

  it("lists every Flow card under Issues before anything is typed, narrowed by project and state", () => {
    const found = search(all, "", {});
    expect(titles(inScope(found, all, "issues", " "))).toEqual(["#12 login is slow", "#14 pay twice"]);
    expect(titles(inScope(found, all, "issues", "", { project: "p2" }))).toEqual(["#14 pay twice"]);
    expect(titles(inScope(found, all, "issues", "", { state: "merged" }))).toEqual([]);
  });
});

describe("scopeCounts", () => {
  it("counts what each part would list for the query", () => {
    const found = search(all, "login", { found: github });
    expect(scopeCounts(found, all, "login")).toEqual({ sessions: 2, ended: 1, issues: 2, actions: 2 });
  });

  it("counts every Flow card under Issues before anything is typed", () => {
    expect(scopeCounts(search(all, ""), all, "")).toMatchObject({ issues: 2, sessions: 2 });
  });
});
