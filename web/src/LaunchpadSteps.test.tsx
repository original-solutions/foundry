import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MachineHeld, Project } from "./api";
import { useCreateWorkspace } from "./Composer";
import { useComposerDrafts } from "./composerDraft";
import type { MachineView } from "./fleet";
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

type Extra = { logins?: string[]; gateway?: MachineHeld["gateway"]; projects?: Project[]; routes?: Routes; lag?: boolean; typed?: string };

async function show({ logins = [], gateway = null, projects = [], routes = {}, lag = false, typed }: Extra = {}) {
  let arrive: () => void = () => {};
  let visit: (on: boolean) => void = () => {};
  const late: Project[] = [];
  function Screen() {
    const [list, setList] = useState(projects);
    const [here, setHere] = useState(true);
    const launch = useCreateWorkspace();
    const drafts = useComposerDrafts();
    useEffect(() => {
      if (typed !== undefined) drafts.change("launch-task", { task: typed });
    }, [drafts]);
    arrive = () => setList([...projects, ...late]);
    visit = setHere;
    return here && <Launchpad projects={list} workspaces={[]} launch={launch} onCreated={() => {}} onMenu={() => {}} held={held(logins, gateway)} settings={settings({ projects: list })} />;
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
  await renderApp(withFleet(<Screen />, { here: ME, machines: [studio] }));
  const sent = (end: string) => fake.reads.filter((c) => c.method === "POST" && c.url.endsWith(end));
  return { fake, sent, arrive: () => act(() => arrive()), visit: (on: boolean) => act(() => visit(on)) };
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
    expect(ticked()).toEqual(TITLES.slice(0, 3));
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
});
