import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MachineHeld, Project } from "./api";
import { useCreateWorkspace } from "./Composer";
import { useComposerDrafts } from "./composerDraft";
import { emptyState, type MachineView } from "./fleet";
import { AGENT_PROVIDERS_SINCE } from "./generated/limits";
import type { AccountRecord, AccountStatus, AgentHeld } from "./generated/wire";
import { Launchpad } from "./Launchpad";
import { ME, OTHER, settings } from "./test-fixtures";
import { endTest, fakeDaemon, FakeSocket, json, renderApp, withFleet, type FakeDaemon, type Routes } from "./test-utils";

vi.mock("@xterm/xterm", async () => (await import("./test-xterm")).xtermMock(1));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() {} } }));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class { onContextLoss() {} dispose() {} } }));

const studio: MachineView = { id: ME, name: "studio", listed: true, status: "online", sample: null, workspaces: [] };
const SETUP = "Set this repo up for Foundry's factory.";
const shop = { owner: "acme", name: "shop", default_branch: "main", private: true, pushed_at: "2026-09-03T00:00:00Z" };
const TITLES = ["Sign in to Claude", "Sign in to GitHub", "Pick a repo", "Start your first task"];

const signedOut = () => json(200, { items: [{ id: "a1", kind: "claude_logged_out", machine: ME, no_account: true, what: "Claude is signed out", todo: "Sign in" }] });
const loggedIn = () => json(200, { items: [] });
const held = (logins: string[], gateway: MachineHeld["gateway"] = null): MachineHeld => ({ logins, skill: true, default: logins[0] ?? null, gateway, vims: null });

const account = (provider: "claude" | "codex", status: AccountStatus, owner = ME): AccountRecord => ({ id: `${provider}-1`, owner, provider, identity: `${provider}/work`, email: "work", directory: "/h/work", status, default_login: provider === "claude" });
const codex: AgentHeld = { provider: "codex", models: [{ model: "gpt-5-codex", efforts: ["low"] }] };

type Extra = { accounts?: AccountRecord[]; agents?: AgentHeld[]; logins?: string[]; gateway?: MachineHeld["gateway"]; projects?: Project[]; routes?: Routes; lag?: boolean; typed?: string; synced?: boolean };

async function show({ accounts = [], agents, logins = [], gateway = null, projects = [], routes = {}, lag = false, typed, synced = true }: Extra = {}) {
  let arrive: () => void = () => {};
  let visit: (on: boolean) => void = () => {};
  let signIn: (logins: string[]) => void = () => {};
  let remove: (name: string) => void = () => {};
  let join: (project: Project) => void = () => {};
  let late: Project[] = [];
  function Screen() {
    const [list, setList] = useState(projects);
    const [here, setHere] = useState(true);
    const [known, setKnown] = useState(logins);
    const launch = useCreateWorkspace();
    const drafts = useComposerDrafts();
    useEffect(() => {
      if (typed !== undefined) drafts.change("launch-task", { task: typed });
    }, [drafts]);
    arrive = () => setList([...projects, ...late]);
    visit = setHere;
    signIn = setKnown;
    join = (project) => setList((was) => [...was, project]);
    remove = (name) => {
      late = late.filter((project) => project.name !== name);
      setList((was) => was.filter((project) => project.name !== name));
    };
    return here && <Launchpad projects={list} workspaces={[]} launch={launch} onCreated={() => {}} onMenu={() => {}} held={held(known, gateway)} settings={settings({ projects: list })} />;
  }
  const fake = fakeDaemon({
    "/api/attention": loggedIn,
    "/api/machines": () => json(200, { me: ME, machines: [{ id: ME, name: "studio", online: true }] }),
    "POST /api/machines/:id/github/repos": () => json(200, { repos: [shop, { ...shop, name: "blog", pushed_at: null }], next: null }),
    "POST /api/machines/:id/github/repo-config": () => json(200, { state: "absent", default_branch: "main", setup_task: SETUP }),
    "POST /api/projects": (init) => {
      const body = JSON.parse(String(init.body)) as Project;
      late.push({ id: body.id, name: body.name, repo: body.repo, login: body.login });
      if (!lag) setTimeout(() => act(() => arrive()), 0);
      return json(201, { id: body.id });
    },
    "POST /api/projects/:id/download": () => json(200, {}),
    ...routes,
  });
  await renderApp(withFleet(<Screen />, { here: ME, machines: [studio], state: { ...emptyState, synced, protocol: AGENT_PROVIDERS_SINCE, accounts, held: { [ME]: { ...held(logins, gateway), agents } } } }));
  const sent = (end: string) => fake.reads.filter((c) => c.method === "POST" && c.url.endsWith(end));
  return { fake, sent, arrive: () => act(() => arrive()), visit: (on: boolean) => act(() => visit(on)), signIn: (now: string[]) => act(() => signIn(now)), remove: (name: string) => act(() => remove(name)), join: (project: Project) => act(() => join(project)) };
}

const attentionRead = async (fake: FakeDaemon) => {
  await waitFor(() => expect(fake.reads.some((call) => call.url.startsWith("/api/attention"))).toBe(true));
  await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
};

const steps = () => within(screen.getByRole("list", { name: "Getting started" })).getAllByRole("listitem").filter((item) => within(item).queryAllByRole("heading").length > 0);
const open = () => steps().filter((step) => step.getAttribute("aria-current") === "step").map((step) => within(step).getAllByRole("heading")[0].textContent);
const ticked = () => steps().map((step) => within(step).getAllByRole("heading")[0].textContent).filter((title) => title?.endsWith(" (done)")).map((title) => title!.replace(" (done)", ""));
const task = () => screen.findByLabelText<HTMLTextAreaElement>("What should Claude work on?");
const pick = async (name: string) => fireEvent.click(await screen.findByRole("option", { name: new RegExp(name) }));

describe("the four first-run steps", () => {
  beforeEach(() => {
    FakeSocket.install();
    vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  });
  afterEach(endTest);

  it("opens on the Claude sign-in when this machine has neither", async () => {
    await show({ routes: { "/api/attention": signedOut } });
    await waitFor(() => expect(open()).toEqual([TITLES[0]]));
    expect(steps().map((step) => within(step).getAllByRole("heading")[0].textContent)).toEqual(TITLES);
    expect(screen.getByRole("button", { name: "Sign in to Claude" })).toBe(document.activeElement);
    expect(ticked()).toEqual([]);
  });

  it("counts a gateway as signed in to Claude, and opens GitHub", async () => {
    const { fake } = await show({ gateway: { url: "stored" } as MachineHeld["gateway"], routes: { "/api/attention": signedOut } });
    await attentionRead(fake);
    expect(open()).toEqual([TITLES[1]]);
    expect(ticked()).toEqual([TITLES[0]]);
    expect(within(steps()[0]).getByText(/gateway/)).toBeDefined();
    expect(screen.getByRole("button", { name: "Sign in with GitHub" })).toBe(document.activeElement);
  });

  it("ticks GitHub with its logins and opens the list", async () => {
    await show({ logins: ["octo", "hubot"] });
    await waitFor(() => expect(open()).toEqual([TITLES[2]]));
    expect(within(steps()[1]).getByText("octo, hubot")).toBeDefined();
    expect(screen.getByRole("combobox", { name: "Search repos" })).toBe(document.activeElement);
  });

  it("does not count another machine's signed-out Claude against this one", async () => {
    const { fake } = await show({ routes: { "/api/attention": () => json(200, { items: [{ id: "a1", kind: "claude_logged_out", machine: OTHER, no_account: true, what: "Claude is signed out", todo: "Sign in" }] }) } });
    await attentionRead(fake);
    expect(open()).toEqual([TITLES[1]]);
  });

  it("goes from the Claude sign-in to GitHub to the list, each dialog closing by itself", async () => {
    await show({
      routes: {
        "/api/attention": signedOut,
        "POST /api/machines/:id/accounts/sign-in": () => json(200, { sign_in: "c1", terminal: "t1" }),
        "POST /api/machines/:id/accounts/sign-in/:id": () => json(200, { state: "signed_in", account: { identity: "me@example.com", email: "me@example.com" } }),
        "POST /api/machines/:id/github/sign-in": () => json(200, { sign_in: "g1", terminal: "t2" }),
        "GET /api/machines/:id/github/sign-in/:id": () => json(200, { state: "signed_in", login: "octo", no_push: [], unchecked: [] }),
      },
    });
    fireEvent.click(await screen.findByRole("button", { name: "Sign in to Claude" }));
    fireEvent.click(await screen.findByRole("button", { name: "Open terminal" }));
    await waitFor(() => expect(open()).toEqual([TITLES[1]]));
    expect(screen.queryByRole("dialog")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Sign in with GitHub" }));
    await waitFor(() => expect(open()).toEqual([TITLES[2]]));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(within(steps()[1]).getByText("octo")).toBeDefined();
    expect(ticked()).toEqual([TITLES[0], TITLES[1]]);
    await waitFor(() => expect(screen.getAllByRole("option")).toHaveLength(2));
  });

  it("adds a picked repo with its login, downloads it, and opens the task on the setup task", async () => {
    let downloaded: (answer: Response) => void = () => {};
    const { fake, sent } = await show({ logins: ["octo"], routes: { "POST /api/projects/:id/download": () => new Promise<Response>((resolve) => (downloaded = resolve)) } });
    await pick("acme/shop");

    expect((await task()).value).toBe(SETUP);
    const [added] = sent("/api/projects");
    expect(added.body).toEqual({ name: "shop", repo: "https://github.com/acme/shop", login: "octo", id: expect.any(String) });
    const id = (added.body as Project).id;
    expect(sent("/repo-config")[0].body).toEqual({ login: "octo", owner: "acme", name: "shop" });
    await waitFor(() => expect(sent("/download").map((c) => c.url)).toEqual([`/api/projects/${id}/download`]));
    expect(fake.reads.filter((c) => c.method === "POST").map((c) => c.url.split("/").pop())).toEqual(["repos", "repo-config", "projects", "download"]);
    expect((screen.getByRole("radio", { name: "shop" }) as HTMLInputElement).checked).toBe(true);
    expect(within(steps()[2]).getByText("Downloading shop…")).toBeDefined();
    await act(async () => downloaded(json(200, {})));
    await waitFor(() => expect(screen.queryByText("Downloading shop…")).toBeNull());
  });

  it("waits for the added project to arrive before it downloads or opens the task", async () => {
    const { sent, arrive } = await show({ logins: ["octo"], lag: true });
    await pick("acme/shop");
    await waitFor(() => expect(sent("/api/projects")).toHaveLength(1));
    expect(await screen.findByText("Adding shop to the fleet…")).toBeDefined();
    expect(open()).toEqual([TITLES[2]]);
    expect(sent("/download")).toEqual([]);
    arrive();
    await task();
    await waitFor(() => expect(sent("/download")).toHaveLength(1));
  });

  it.each([{ state: "present", default_branch: "main" }, { state: "unknown" }])("leaves the task empty for a repo whose config is $state", async (config) => {
    await show({ logins: ["octo"], routes: { "POST /api/machines/:id/github/repo-config": () => json(200, config) } });
    await pick("acme/shop");
    expect((await task()).value).toBe("");
  });

  it("keeps a task typed before the pick over the setup task", async () => {
    await show({ logins: ["octo"], typed: "My own words" });
    await pick("acme/shop");
    expect((await task()).value).toBe("My own words");
  });

  it("adds nothing for a repo with no commits", async () => {
    const { sent } = await show({ logins: ["octo"], routes: { "POST /api/machines/:id/github/repo-config": () => json(200, { state: "empty" }) } });
    await pick("acme/shop");
    expect((await screen.findByText("shop has no commits yet. Push one, then pick it again.")).getAttribute("role")).toBe("alert");
    expect(sent("/api/projects")).toEqual([]);
    expect(open()).toEqual([TITLES[2]]);
  });

  it("says why a pick failed and sends the retry under the same id", async () => {
    let refuse = true;
    const ids: string[] = [];
    await show({
      logins: ["octo"],
      routes: {
        "POST /api/projects": (init) => {
          ids.push((JSON.parse(String(init.body)) as Project).id);
          return refuse ? json(504, { error: "no answer from studio" }) : json(201, { id: ids[0] });
        },
      },
    });
    await pick("acme/shop");
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("no answer from studio");
    refuse = false;
    fireEvent.click(within(alert).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(ids).toHaveLength(2));
    expect(ids[1]).toBe(ids[0]);
  });

  it("keeps the project and the task when the download fails, and tries it again", async () => {
    let refuse = true;
    const { sent } = await show({ logins: ["octo"], routes: { "POST /api/projects/:id/download": () => (refuse ? json(502, { error: "octo cannot read acme/shop" }) : json(200, {})) } });
    await pick("acme/shop");
    const box = await task();
    fireEvent.change(box, { target: { value: "My own words" } });
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("octo cannot read acme/shop");
    expect(ticked()).toContain(TITLES[2]);
    refuse = false;
    fireEvent.click(within(alert).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByText(/octo cannot read/)).toBeNull());
    expect(sent("/download")).toHaveLength(2);
    expect(box.value).toBe("My own words");
  });

  it("takes an address with no GitHub sign-in, and leaves the task empty", async () => {
    const { sent } = await show();
    await waitFor(() => expect(open()).toEqual([TITLES[1]]));
    fireEvent.click(screen.getByRole("button", { name: "Use a repo address instead" }));
    expect(screen.getByLabelText("Repo URL")).toBe(document.activeElement);
    expect(open()).toEqual([TITLES[2]]);
    fireEvent.change(screen.getByLabelText("Repo URL"), { target: { value: "https://github.com/acme/shop" } });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    expect((await task()).value).toBe("");
    expect(ticked()).toEqual([TITLES[0], TITLES[2]]);
    expect(sent("/repo-config")).toEqual([]);
  });

  it("offers the address when the list cannot be read", async () => {
    await show({ logins: ["octo"], routes: { "POST /api/machines/:id/github/repos": () => json(502, { error: "GitHub did not answer" }) } });
    expect((await screen.findByRole("alert")).textContent).toContain("GitHub did not answer");
    fireEvent.click(screen.getByRole("button", { name: "Use a repo address instead" }));
    expect(screen.getByLabelText("Repo URL")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Choose from my repos" }));
    expect(screen.getByRole("combobox", { name: "Search repos" })).toBeDefined();
  });

  it("opens a reload on the first step not done, with the finished ones ticked", async () => {
    await show({ logins: ["octo"], projects: [{ id: "p1", name: "shop", repo: "https://github.com/acme/shop", login: "octo" }] });
    await waitFor(() => expect(open()).toEqual([TITLES[3]]));
    await waitFor(() => expect(ticked()).toEqual(TITLES.slice(0, 3)));
    expect(within(steps()[2]).getByText("https://github.com/acme/shop")).toBeDefined();
    expect(await task()).toBe(document.activeElement);
  });

  const shopProject: Project = { id: "p1", name: "shop", repo: "https://github.com/acme/shop", login: "octo" };

  it("offers the setup task again after a reload, and only once", async () => {
    const { sent, visit } = await show({ logins: ["octo"], projects: [shopProject] });
    const box = await task();
    await waitFor(() => expect(box.value).toBe(SETUP));
    expect(sent("/repo-config").map((c) => c.body)).toEqual([{ login: "octo", owner: "acme", name: "shop" }]);
    fireEvent.change(box, { target: { value: "" } });
    visit(false);
    visit(true);
    const back = await task();
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(back.value).toBe("");
    expect(sent("/repo-config")).toHaveLength(1);
  });

  it.each([
    ["present", () => json(200, { state: "present", default_branch: "main" })],
    ["unknown", () => json(200, { state: "unknown" })],
    ["unreadable", () => json(502, { error: "GitHub did not answer" })],
  ])("leaves the task empty after a reload when the config is %s", async (_, answer) => {
    const { sent } = await show({ logins: ["octo"], projects: [shopProject], routes: { "POST /api/machines/:id/github/repo-config": answer } });
    const box = await task();
    await waitFor(() => expect(sent("/repo-config")).toHaveLength(1));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(box.value).toBe("");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("asks nothing after a reload for a project with no login", async () => {
    const { fake, sent } = await show({ logins: ["octo"], projects: [{ ...shopProject, login: undefined }] });
    const box = await task();
    await attentionRead(fake);
    expect(sent("/repo-config")).toEqual([]);
    expect(box.value).toBe("");
  });

  it("keeps a task typed after a reload while the setup task is on its way", async () => {
    let answer: (answer: Response) => void = () => {};
    const { sent } = await show({ logins: ["octo"], projects: [shopProject], routes: { "POST /api/machines/:id/github/repo-config": () => new Promise<Response>((resolve) => (answer = resolve)) } });
    const box = await task();
    await waitFor(() => expect(sent("/repo-config")).toHaveLength(1));
    fireEvent.change(box, { target: { value: "My own words" } });
    await act(async () => answer(json(200, { state: "absent", default_branch: "main", setup_task: SETUP })));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(box.value).toBe("My own words");
  });

  describe("when the fleet or its accounts change under it", () => {
    const unread = { "/api/attention": () => new Promise<Response>(() => {}) };
    const blogProject: Project = { id: "p2", name: "blog", repo: "https://github.com/acme/blog", login: "octo" };

    it.each<[string, AccountRecord[], number]>([
      ["this machine's record is signed out", [account("claude", "signed_out")], 0],
      ["this machine's record is ready", [account("claude", "ready")], 1],
      ["there are no records", [], 0],
      ["only another machine's record is ready", [account("claude", "ready", OTHER)], 0],
    ])("goes by the account records until attention is read, when %s", async (_, accounts, step) => {
      const { fake } = await show({ accounts, routes: unread });
      await attentionRead(fake);
      expect(open()).toEqual([TITLES[step]]);
      expect(ticked()).toEqual(TITLES.slice(0, step));
    });

    it.each<[string, Routes]>([
      ["is not read yet", unread],
      ["cannot be read", { "/api/attention": () => json(502, { error: "no answer" }) }],
    ])("says neither signed in nor signed out while attention %s, and still takes a task", async (_, routes) => {
      const { fake } = await show({ projects: [blogProject], routes });
      await attentionRead(fake);
      expect(open()).toEqual([TITLES[3]]);
      expect(ticked()).toEqual([TITLES[2]]);
      expect(within(steps()[0]).getByText("Checking the Claude sign-in on this machine…")).toBeDefined();
      expect(within(steps()[0]).queryByText(/signed in/i)).toBeNull();
    });

    it.each<[string, Routes]>([
      ["the daemon's first login check is pending", { "/api/attention": () => json(200, { items: [], dismissed: [], login_pending: true }) }],
      ["attention is not read yet", unread],
      ["attention cannot be read", { "/api/attention": () => json(502, { error: "no answer" }) }],
    ])("takes a task beside a signed-out account record while %s", async (_, routes) => {
      const { fake } = await show({ projects: [blogProject], accounts: [account("claude", "signed_out")], routes });
      await attentionRead(fake);
      expect(within(steps()[0]).getByText("Checking the Claude sign-in on this machine…")).toBeDefined();
      expect(open()).toEqual([TITLES[3]]);
      expect(ticked()).toEqual([TITLES[2]]);
    });

    it("does not tick the Claude step before the account records are read either", async () => {
      const { fake } = await show({ synced: false, routes: unread });
      await attentionRead(fake);
      expect(open()).toEqual([TITLES[0]]);
      expect(ticked()).toEqual([]);
    });

    it("ticks the Claude step once attention says nothing is signed out", async () => {
      let answer: (answer: Response) => void = () => {};
      const { fake } = await show({ routes: { "/api/attention": () => new Promise<Response>((resolve) => (answer = resolve)) } });
      await attentionRead(fake);
      expect(ticked()).toEqual([]);
      await act(async () => answer(loggedIn()));
      await waitFor(() => expect(open()).toEqual([TITLES[1]]));
      expect(ticked()).toEqual([TITLES[0]]);
      expect(within(steps()[0]).getByText("Signed in on this machine")).toBeDefined();
    });

    const WHY = "Claude Code's default login on this machine could not be checked; see the daemon log";
    const unchecked = { "/api/attention": () => json(200, { items: [{ id: "a1", kind: "claude_logged_out", machine: ME, what: WHY, todo: "See the daemon log" }] }) };

    it("leaves the Claude step open and says why when the login could not be checked", async () => {
      await show({ routes: unchecked });
      expect(await within(steps()[0]).findByText(WHY)).toBeDefined();
      expect(open()).toEqual([TITLES[0]]);
      expect(ticked()).toEqual([]);
      expect(screen.getByRole("button", { name: "Sign in to Claude" })).toBeDefined();
    });

    it("says why beside an open task when the fleet has a project", async () => {
      await show({ projects: [blogProject], routes: unchecked });
      expect(await within(steps()[0]).findByText(WHY)).toBeDefined();
      expect(open()).toEqual([TITLES[3]]);
      expect(ticked()).toEqual([TITLES[2]]);
    });

    it("says why when the account it holds here cannot start", async () => {
      await show({ accounts: [account("claude", "signed_out")], routes: unchecked });
      expect(await within(steps()[0]).findByText(WHY)).toBeDefined();
      expect(ticked()).toEqual([]);
    });

    it("ticks the Claude step on a usable account whose login could not be checked", async () => {
      const { fake } = await show({ accounts: [account("claude", "ready")], routes: unchecked });
      await attentionRead(fake);
      expect(ticked()).toEqual([TITLES[0]]);
      expect(screen.queryByText(WHY)).toBeNull();
    });

    it.each<[string, Project[], number, string[]]>([
      ["with no project", [], 0, []],
      ["with a project", [blogProject], 3, [TITLES[2]]],
    ])("reads as checking while the daemon's first login check is pending, %s", async (_, projects, step, done) => {
      const { fake } = await show({ projects, routes: { "/api/attention": () => json(200, { items: [], dismissed: [], login_pending: true }) } });
      await attentionRead(fake);
      expect(within(steps()[0]).getByText("Checking the Claude sign-in on this machine…")).toBeDefined();
      expect(open()).toEqual([TITLES[step]]);
      expect(ticked()).toEqual(done);
    });

    it.each([[{ state: "absent", default_branch: "main" }], [{ state: "new" }], [{}]])("adds the repo and leaves the task empty when its config answer is %j", async (answer) => {
      await show({ logins: ["octo"], routes: { "POST /api/machines/:id/github/repo-config": () => json(200, answer) } });
      await pick("shop");
      expect((await task()).value).toBe("");
    });

    it("keeps the repo list while the page is away", async () => {
      const pages: Routes = {
        "POST /api/machines/:id/github/repos": (init) => {
          const { page } = JSON.parse(String(init.body)) as { page: number };
          return json(200, page === 1 ? { repos: [shop], next: 2 } : { repos: [{ ...shop, name: "blog" }], next: null });
        },
      };
      const { sent, visit } = await show({ logins: ["octo"], routes: pages });
      await waitFor(() => expect(screen.getAllByRole("option")).toHaveLength(2));
      expect(sent("/repos")).toHaveLength(2);

      visit(false);
      visit(true);
      await waitFor(() => expect(screen.getAllByRole("option")).toHaveLength(2));
      await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
      expect(sent("/repos")).toHaveLength(2);
    });

    const configs: Routes = {
      "POST /api/machines/:id/github/repo-config": (init) => {
        const { name } = JSON.parse(String(init.body)) as { name: string };
        return json(200, name === "shop" ? { state: "absent", default_branch: "main", setup_task: SETUP } : { state: "present", default_branch: "main" });
      },
    };

    it("takes the setup task of a removed project out of the box before the next repo is picked", async () => {
      const { remove } = await show({ logins: ["octo"], routes: configs });
      await pick("acme/shop");
      expect((await task()).value).toBe(SETUP);
      remove("shop");
      await pick("acme/blog");
      expect((await task()).value).toBe("");
      expect((screen.getByRole("radio", { name: "blog" }) as HTMLInputElement).checked).toBe(true);
    });

    it("takes it out when the project is removed while the page is away, and when a reload had filled it", async () => {
      const { remove, visit } = await show({ logins: ["octo"], projects: [shopProject, blogProject], routes: configs });
      const box = await task();
      await waitFor(() => expect(box.value).toBe(SETUP));
      visit(false);
      remove("shop");
      visit(true);
      const back = await task();
      await waitFor(() => expect(back.value).toBe(""));
      expect((screen.getByRole("radio", { name: "blog" }) as HTMLInputElement).checked).toBe(true);
    });

    it("offers the project that is left its own setup task", async () => {
      const { remove } = await show({
        logins: ["octo"],
        projects: [shopProject, blogProject],
        routes: { "POST /api/machines/:id/github/repo-config": (init) => json(200, { state: "absent", default_branch: "main", setup_task: `Set up ${(JSON.parse(String(init.body)) as { name: string }).name}` }) },
      });
      const box = await task();
      await waitFor(() => expect(box.value).toBe("Set up shop"));
      remove("shop");
      await waitFor(() => expect(box.value).toBe("Set up blog"));
    });

    it("keeps a setup task the person edited when its project is removed", async () => {
      const { remove } = await show({ logins: ["octo"], routes: configs });
      await pick("acme/shop");
      fireEvent.change(await task(), { target: { value: `${SETUP} And add a linter.` } });
      remove("shop");
      await pick("acme/blog");
      expect((await task()).value).toBe(`${SETUP} And add a linter.`);
    });

    it("keeps the setup task while its project is still on its way", async () => {
      const { sent, arrive } = await show({ logins: ["octo"], lag: true });
      await pick("acme/shop");
      await waitFor(() => expect(sent("/api/projects")).toHaveLength(1));
      await screen.findByText("Adding shop to the fleet…");
      await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
      arrive();
      expect((await task()).value).toBe(SETUP);
      expect(sent("/repo-config")).toHaveLength(1);
    });

    it("gives a repo picked after another was refused an id and a name of its own", async () => {
      let refuse = true;
      const { sent } = await show({ logins: ["octo"], routes: { "POST /api/projects": () => (refuse ? json(504, { error: "no answer from studio" }) : json(201, { id: "x" })) } });
      await pick("acme/shop");
      await screen.findByText("no answer from studio");
      refuse = false;
      await pick("acme/blog");
      await waitFor(() => expect(sent("/api/projects")).toHaveLength(2));
      const [first, second] = sent("/api/projects").map((call) => call.body as Project);
      expect(second).toEqual({ name: "blog", repo: "https://github.com/acme/blog", login: "octo", id: expect.any(String) });
      expect(second.id).not.toBe(first.id);
    });

    it("goes back to the list when the project it added is removed, and adds it again under a new id", async () => {
      const { sent, remove } = await show({ logins: ["octo"] });
      await pick("acme/shop");
      await task();
      await waitFor(() => expect(sent("/download")).toHaveLength(1));
      remove("shop");
      await waitFor(() => expect(open()).toEqual([TITLES[2]]));
      expect(screen.queryByText(/^Adding/)).toBeNull();
      expect(screen.getByRole("button", { name: "Use a repo address instead" })).toBeDefined();

      await pick("acme/shop");
      await task();
      await waitFor(() => expect(sent("/download")).toHaveLength(2));
      const ids = sent("/api/projects").map((call) => (call.body as Project).id);
      expect(new Set(ids).size).toBe(2);
      expect(sent("/download").map((call) => call.url)).toEqual(ids.map((id) => `/api/projects/${id}/download`));
    });

    it("moves to the project that is left, without the removed one's failed download", async () => {
      const { remove, join } = await show({ logins: ["octo"], routes: { "POST /api/projects/:id/download": () => json(502, { error: "octo cannot read acme/shop" }) } });
      await pick("acme/shop");
      await screen.findByText("octo cannot read acme/shop");
      join(blogProject);
      remove("shop");
      await waitFor(() => expect(within(steps()[2]).getByText("https://github.com/acme/blog")).toBeDefined());
      expect(open()).toEqual([TITLES[3]]);
      expect(screen.queryByText("octo cannot read acme/shop")).toBeNull();
    });

    it("opens the task for a project when another agent is signed in here and Claude is not", async () => {
      const { fake } = await show({ projects: [blogProject], agents: [codex], accounts: [account("codex", "ready")], routes: { "/api/attention": signedOut } });
      await attentionRead(fake);
      await waitFor(() => expect(open()).toEqual([TITLES[3]]));
      expect(ticked()).toEqual([TITLES[2]]);
      expect(within(steps()[0]).getByText("Not signed in. You can do this later in Settings.")).toBeDefined();
      expect(screen.queryByText(/No Claude account is signed in/)).toBeNull();
    });

    it.each<[string, Extra]>([
      ["no other agent can start here", { projects: [blogProject], agents: [codex], accounts: [account("codex", "signed_out")] }],
      ["there is no project", { agents: [codex], accounts: [account("codex", "ready")] }],
    ])("stays on the Claude sign-in when %s", async (_, given) => {
      const { fake } = await show({ ...given, routes: { "/api/attention": signedOut } });
      await attentionRead(fake);
      await waitFor(() => expect(open()).toEqual([TITLES[0]]));
    });

    it("counts a login once however GitHub and the machine spell it", async () => {
      const { signIn } = await show({
        routes: {
          "POST /api/machines/:id/github/sign-in": () => json(200, { sign_in: "g1", terminal: "t2" }),
          "GET /api/machines/:id/github/sign-in/:id": () => json(200, { state: "signed_in", login: "Octo-Cat", no_push: [], unchecked: [] }),
        },
      });
      fireEvent.click(await screen.findByRole("button", { name: "Sign in with GitHub" }));
      await waitFor(() => expect(within(steps()[1]).getByText("Octo-Cat")).toBeDefined());
      signIn(["octo-cat"]);
      expect(within(steps()[1]).getByText("octo-cat")).toBeDefined();
      await waitFor(() => expect(screen.getAllByRole("option")).toHaveLength(2));
    });
  });
});
