import { onlineManager } from "@tanstack/react-query";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState, type ComponentProps } from "react";
import type { Project } from "./api";
import { afterEach, describe, expect, it, vi } from "vitest";
import { safeBranch } from "./branch";
import { taskName, useCreateWorkspace } from "./Composer";
import { repoName } from "./FirstRepo";
import type { WorkspaceView } from "./fleet";
import { Launchpad } from "./Launchpad";
import { primaryButton } from "./Modal";
import { ME, settings } from "./test-fixtures";
import { fakeDaemon, json, mockFetch, renderApp, type Call } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

function pickModel(model: string) {
  fireEvent.click(screen.getByRole("button", { name: /^Model / }));
  fireEvent.click(within(within(screen.getByTestId("model-picker-popover")).getByRole("group", { name: "Models" })).getByRole("button", { name: model }));
}

const projects = [...settings().projects, { id: "p2", name: "other", repo: "/tmp/other.git" }];

function Harness(props: Partial<ComponentProps<typeof Launchpad>>) {
  const launch = useCreateWorkspace();
  return <Launchpad projects={projects} workspaces={[]} launch={launch} onCreated={() => {}} onMenu={() => {}} {...props} />;
}

const promptBox = () => screen.getByLabelText("What should Claude work on?");
const start = () => screen.getByRole("button", { name: /^Start/ }) as HTMLButtonElement;
const cutAt100Bytes = Array.from({ length: 4 }, () => "가나다라마바사아자").join(" ");
const sentNames = (calls: Call[]) => calls.map((c) => (c.body as { name?: string } | undefined)?.name);

function fleetOf(...answers: Response[]): Call[] {
  const machines = { me: ME, machines: [{ id: ME, name: "studio", online: true }, { id: "m2", name: "laptop", online: true }] };
  return fakeDaemon({ "/api/machines": () => json(200, machines) }, ...answers).calls;
}

describe("taskName", () => {
  it("names a task by the first words of its first line, lower case, without closing punctuation", () => {
    expect(taskName("Fix the login redirect after sign-in.\nThen run the tests.")).toBe("fix the login redirect after");
    expect(taskName("\n\n  Tidy README!  ")).toBe("tidy readme");
    expect(taskName("   ")).toBe("");
  });

  it("keeps a name to 40 characters, cut at a word", () => {
    expect(taskName("internationalisation localisation accessibility")).toBe("internationalisation localisation");
  });

  it("names a task after the pull request or issue it points at, without a slash command's slash or other links", () => {
    expect(taskName("/review-loop https://github.com/original-solutions/people-hub/pull/1181")).toBe("review-loop pr 1181");
    expect(taskName("/review-loop https://github.com/o/r/pull/1181/files#diff-1")).toBe("review-loop pr 1181");
    expect(taskName("Fix https://github.com/o/r/issues/42 on mobile")).toBe("fix issue 42 on mobile");
    expect(taskName("review PR#1181 and fix the failing tests")).toBe("review pr 1181 and fix");
    expect(taskName("Review pr #7 then Issue #9")).toBe("review pr 7 then issue");
    expect(taskName("close issue#12")).toBe("close issue 12");
    expect(taskName("See https://example.com/docs for the API")).toBe("see for the api");
  });

  it("reads a reference or link with punctuation or brackets around it, and keeps a later word's slash", () => {
    expect(taskName("close Issue #9")).toBe("close issue 9");
    expect(taskName("review PR #1181, then fix it")).toBe("review pr 1181 then fix");
    expect(taskName("Review https://github.com/o/r/pull/12.")).toBe("review pr 12");
    expect(taskName("see https://github.com/o/r/pull/3?x=1")).toBe("see pr 3");
    expect(taskName("Answer (https://github.com/o/r/pull/5) today")).toBe("answer pr 5 today");
    expect(taskName("Fix the docs (https://example.com/docs) today")).toBe("fix the docs today");
    expect(taskName("fix /api route")).toBe("fix /api route");
  });
});

describe("repoName", () => {
  it("names a project by the last part of its repo's address, without .git", () => {
    expect(repoName("git@github.com:acme/storefront.git")).toBe("storefront");
    expect(repoName("https://github.com/acme/billing-api")).toBe("billing-api");
    expect(repoName("https://github.com/acme/docs-site.git/")).toBe("docs-site");
    expect(repoName("ssh://git@git.example.com:2222/team/api.git")).toBe("api");
    expect(repoName("/srv/git/widgets.git")).toBe("widgets");
    expect(repoName("https://bot:hunter2@github.com/acme/shop.git")).toBe("shop");
  });

  it("gives nothing for an address with no name in it", () => {
    expect(repoName("   ")).toBe("");
    expect(repoName(".git")).toBe("");
  });
});

describe("Launchpad", () => {
  it("asks what Claude should work on, and names the workspace and its branch from the task as it is typed", async () => {
    await renderApp(<Harness />);

    expect(screen.getByRole("heading", { name: "What should Claude work on?" })).toBeDefined();
    fireEvent.change(promptBox(), { target: { value: "Fix the login redirect.\nKeep it small." } });

    expect(screen.getByLabelText("Branch").textContent).toBe("fix-the-login-redirect");
    expect((screen.getByLabelText("Workspace name") as HTMLInputElement).placeholder).toBe("fix the login redirect");
  });

  it("makes the workspace in the picked project and starts Claude on the task, then hands over the session", async () => {
    const calls = mockFetch(json(201, { id: "w1" }), json(201, { id: "s1" }));
    const created = vi.fn();
    await renderApp(<Harness onCreated={created} />);

    fireEvent.change(promptBox(), { target: { value: "  Fix the login redirect.\nKeep it small. " } });
    fireEvent.click(screen.getByRole("radio", { name: "other" }));
    fireEvent.keyDown(promptBox(), { key: "Enter", metaKey: true });

    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0]).toEqual({ url: "/api/workspaces", method: "POST", body: { project: "p2", base: "", name: "fix the login redirect" } });
    expect(calls[1]).toEqual({ url: "/api/workspaces/w1/sessions", method: "POST", body: { model: "opus", effort: "high", prompt: "Fix the login redirect.\nKeep it small." } });
    await waitFor(() => expect(created).toHaveBeenCalledWith("s1", null));
  });

  it("takes a typed name, base and model over what it would pick", async () => {
    const calls = mockFetch(json(201, { id: "w1" }), json(201, { id: "s1" }));
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: "Fix the login redirect." } });
    fireEvent.change(screen.getByLabelText("Workspace name"), { target: { value: "login" } });
    fireEvent.change(screen.getByLabelText("Base"), { target: { value: "dev" } });
    pickModel("sonnet");
    expect(screen.getByLabelText("Branch").textContent).toBe("login");
    fireEvent.click(start());

    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0].body).toEqual({ project: "p1", base: "dev", name: "login" });
    expect(calls[1].body).toEqual({ model: "sonnet", effort: "high", prompt: "Fix the login redirect." });
  });

  it("starts nothing until there is a task or a name, and Enter alone writes a new line", async () => {
    const calls = mockFetch();
    await renderApp(<Harness />);

    expect(start().disabled).toBe(true);
    fireEvent.keyDown(promptBox(), { key: "Enter", metaKey: true });
    fireEvent.change(promptBox(), { target: { value: "Fix it" } });
    fireEvent.keyDown(promptBox(), { key: "Enter" });
    expect(start().disabled).toBe(false);
    expect(calls).toEqual([]);
    expect(primaryButton.split(" ").filter((c) => !start().classList.contains(c))).toEqual([]);
  });

  it("says what it is doing while it works", async () => {
    vi.stubGlobal("fetch", vi.fn(() => new Promise(() => {})));
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: "Fix it" } });
    fireEvent.click(start());

    expect(await screen.findByText("Making fix-it from the default branch…")).toBeDefined();
    expect(start().disabled).toBe(true);
  });

  it("says what went wrong when the session does not start, and lets the board show the workspace it made", async () => {
    mockFetch(json(201, { id: "w1" }), json(500, { error: "claude not found" }));
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: "Fix it" } });
    fireEvent.click(start());

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toMatch(/The workspace was made, but its session did not start: claude not found/);
    expect(start().disabled).toBe(true);
    fireEvent.click(within(alert).getByRole("button", { name: "Go to the board" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });

  it("numbers a suggested name the daemon refuses as taken, makes the workspace under the first it accepts, and shows that name", async () => {
    const taken = json(409, { error: "a branch or worktree named review-loop-pr-1181 already exists in this project; give the workspace another name" });
    const calls = mockFetch(taken, json(201, { id: "w1" }), json(201, { id: "s1" }));
    const created = vi.fn();
    await renderApp(<Harness onCreated={created} />);

    fireEvent.change(promptBox(), { target: { value: "/review-loop https://github.com/original-solutions/people-hub/pull/1181" } });
    expect(screen.getByLabelText("Branch").textContent).toBe("review-loop-pr-1181");
    fireEvent.click(start());

    await waitFor(() => expect(created).toHaveBeenCalledWith("s1", null));
    expect(sentNames(calls)).toEqual(["review-loop pr 1181", "review-loop pr 1181 2", undefined]);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByLabelText("Branch").textContent).toBe("review-loop-pr-1181-2");
    expect((screen.getByLabelText("Workspace name") as HTMLInputElement).placeholder).toBe("review-loop pr 1181 2");
  });

  it("shows the numbered name a workspace was made under when its session then does not start", async () => {
    const taken = json(409, { error: "a branch or worktree named review-loop-pr-1181 already exists in this project" });
    const calls = mockFetch(taken, json(201, { id: "w1" }), json(500, { error: "claude not found" }));
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: "/review-loop https://github.com/original-solutions/people-hub/pull/1181" } });
    fireEvent.click(start());

    expect((await screen.findByRole("alert")).textContent).toMatch(/its session did not start: claude not found/);
    expect(sentNames(calls)).toEqual(["review-loop pr 1181", "review-loop pr 1181 2", undefined]);
    expect(screen.getByLabelText("Branch").textContent).toBe("review-loop-pr-1181-2");
    expect((screen.getByLabelText("Workspace name") as HTMLInputElement).placeholder).toBe("review-loop pr 1181 2");
  });

  it.each([
    ["a picked machine", "m2", {}],
    ["letting Foundry choose", "choose", { model: "opus", effort: "high", prompt: "Fix it" }],
  ])("numbers a refused suggested name on %s and keeps the rest of the request as it was", async (_, machine, session) => {
    const calls = fleetOf(json(409, { error: "a branch or worktree named fix-it already exists in this project" }), json(500, { error: "stop here" }));
    await renderApp(<Harness />);

    const picker = (await screen.findByLabelText("Machine")) as HTMLSelectElement;
    fireEvent.change(promptBox(), { target: { value: "Fix it" } });
    fireEvent.change(picker, { target: { value: machine } });
    fireEvent.click(start());

    await screen.findByRole("alert");
    const sent = { project: "p1", base: "", machine, ...session };
    expect(calls.map((c) => c.body)).toEqual([
      { ...sent, name: "fix it" },
      { ...sent, name: "fix it 2" },
    ]);
  });

  it("shows the name a second Start will send, not the one an earlier create was numbered to, while it waits to go out", async () => {
    mockFetch(json(409, { error: "a branch or worktree named fix-it already exists in this project" }), json(400, { error: "no base branch main" }));
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: "Fix it" } });
    fireEvent.click(start());
    expect((await screen.findByRole("alert")).textContent).toMatch(/no base branch main/);

    onlineManager.setOnline(false);
    try {
      fireEvent.click(start());
      expect(await screen.findByText("Making fix-it from the default branch…")).toBeDefined();
      expect(screen.getByLabelText("Branch").textContent).toBe("fix-it");
    } finally {
      onlineManager.setOnline(true);
    }
  });

  it("gives up on a suggested name after 20 tries and says why", async () => {
    const calls = mockFetch(...Array.from({ length: 20 }, () => json(409, { error: "a branch or worktree named fix-it already exists in this project" })));
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: "Fix it" } });
    fireEvent.click(start());

    expect((await screen.findByRole("alert")).textContent).toMatch(/already exists in this project/);
    expect(sentNames(calls)).toEqual(["fix it", ...Array.from({ length: 19 }, (_, i) => `fix it ${i + 2}`)]);
  });

  it("does not number a typed name the daemon refuses as taken", async () => {
    const calls = mockFetch(json(409, { error: "a branch or worktree named login already exists in this project; give the workspace another name" }));
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: "Fix it" } });
    fireEvent.change(screen.getByLabelText("Workspace name"), { target: { value: "login" } });
    fireEvent.click(start());

    expect((await screen.findByRole("alert")).textContent).toMatch(/a branch or worktree named login already exists/);
    expect(sentNames(calls)).toEqual(["login"]);
  });

  it("does not number a suggested name refused for another reason", async () => {
    const calls = mockFetch(json(400, { error: "no base branch dev" }));
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: "Fix it" } });
    fireEvent.click(start());

    expect((await screen.findByRole("alert")).textContent).toMatch(/no base branch dev/);
    expect(sentNames(calls)).toEqual(["fix it"]);
  });

  it("tries a name made of long words once when numbering it would not change its branch", async () => {
    const calls = mockFetch(json(409, { error: "a branch or worktree named that already exists in this project" }));
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: cutAt100Bytes } });
    fireEvent.click(start());

    expect((await screen.findByRole("alert")).textContent).toMatch(/already exists/);
    expect(sentNames(calls)).toEqual([cutAt100Bytes]);
  });

  it("suggests no name, and says which workspace has it, when numbering a held name would not change its branch", async () => {
    const held = { project: "demo", branch: safeBranch(cutAt100Bytes), sessions: [] } as unknown as WorkspaceView;
    await renderApp(<Harness workspaces={[held]} />);

    fireEvent.change(promptBox(), { target: { value: cutAt100Bytes } });

    expect(screen.queryByLabelText("Branch")).toBeNull();
    expect(screen.getByText(`demo already has a workspace on ${safeBranch(cutAt100Bytes)}. Pick another name.`)).toBeDefined();
    expect(start().disabled).toBe(true);
  });

  it("says nothing is taken while the box is empty, even when a workspace is on the branch an empty name gives", async () => {
    const held = { project: "demo", branch: safeBranch(""), sessions: [] } as unknown as WorkspaceView;
    await renderApp(<Harness workspaces={[held]} />);

    expect(screen.queryByText(/already has a workspace/)).toBeNull();
  });

  it("still tries 20 names when an open workspace holds one of the numbered ones", async () => {
    const held = { project: "demo", branch: "fix-it-2", sessions: [] } as unknown as WorkspaceView;
    const calls = mockFetch(...Array.from({ length: 20 }, () => json(409, { error: "a branch or worktree named that already exists in this project" })));
    await renderApp(<Harness workspaces={[held]} />);

    fireEvent.change(promptBox(), { target: { value: "Fix it" } });
    fireEvent.click(start());

    await screen.findByRole("alert");
    expect(sentNames(calls)).toEqual(["fix it", ...Array.from({ length: 19 }, (_, i) => `fix it ${i + 3}`)]);
  });

  const byAddress = async () => fireEvent.click(await screen.findByRole("button", { name: "Use a repo address instead" }));
  const signedIn = (...answers: Response[]) => fakeDaemon({ "/api/attention": () => json(200, { items: [] }) }, ...answers).calls;

  it("asks for a repo before the task when the fleet has no project, with no task box to type into yet", async () => {
    signedIn();
    await renderApp(<Harness projects={[]} />);
    await byAddress();

    const steps = screen.getByRole("list", { name: "Getting started" });
    expect(within(steps).getAllByRole("heading").map((h) => h.textContent)).toEqual(["Sign in to Claude (done)", "Sign in to GitHub", "Pick a repo", "Start your first task"]);
    expect(within(steps).getAllByRole("listitem").map((step) => step.getAttribute("aria-current"))).toEqual([null, null, "step", null]);
    expect(screen.getByLabelText("Repo URL")).toBe(document.activeElement);
    expect(screen.queryByLabelText("What should Claude work on?")).toBeNull();
    expect(screen.queryByText(/No projects yet/)).toBeNull();
  });

  it("names the project from its repo as the URL is typed, and adds it under that name", async () => {
    const calls = signedIn(json(201, { id: "p9" }));
    await renderApp(<Harness projects={[]} />);
    await byAddress();

    const add = screen.getByRole("button", { name: "Add" }) as HTMLButtonElement;
    expect(add.disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Repo URL"), { target: { value: " git@github.com:acme/storefront.git " } });
    expect((screen.getByLabelText("Project name") as HTMLInputElement).placeholder).toBe("storefront");
    fireEvent.click(add);

    await waitFor(() => expect(calls).toEqual([{ url: "/api/projects", method: "POST", body: { name: "storefront", repo: "git@github.com:acme/storefront.git", id: expect.stringMatching(/^[0-9a-f-]{36}$/), check: true } }]));
  });

  it("takes a typed project name over the one from the repo", async () => {
    const calls = signedIn(json(201, { id: "p9" }));
    await renderApp(<Harness projects={[]} />);
    await byAddress();

    fireEvent.change(screen.getByLabelText("Repo URL"), { target: { value: "https://github.com/acme/shop" } });
    fireEvent.change(screen.getByLabelText("Project name"), { target: { value: "web" } });
    fireEvent.submit(screen.getByLabelText("Repo URL"));

    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toMatchObject({ name: "web", repo: "https://github.com/acme/shop" });
  });

  it("says why the daemon refused a repo and keeps what was typed, sending a retry under the same id", async () => {
    const calls = signedIn(json(504, { error: "no answer from studio, the acting coordinator, in time" }), json(201, { id: "p9" }));
    await renderApp(<Harness projects={[]} />);
    await byAddress();

    fireEvent.change(screen.getByLabelText("Repo URL"), { target: { value: "git@github.com:acme/storefront.git" } });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));

    expect((await screen.findByRole("alert")).textContent).toMatch(/no answer from studio/);
    expect((screen.getByLabelText("Repo URL") as HTMLInputElement).value).toBe("git@github.com:acme/storefront.git");
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect((calls[1].body as { id: string }).id).toBe((calls[0].body as { id: string }).id);
  });

  it("ticks the repo off once the project arrives, then opens the task box on it", async () => {
    signedIn(json(201, { id: "p9" }));
    const storefront: Project = { id: "p9", name: "storefront", repo: "git@github.com:acme/storefront.git" };
    function Growing() {
      const [list, setList] = useState<Project[]>([]);
      return (
        <>
          <Harness projects={list} />
          <button type="button" onClick={() => setList([storefront])}>
            settings arrive
          </button>
        </>
      );
    }
    await renderApp(<Growing />);
    await byAddress();

    fireEvent.change(screen.getByLabelText("Repo URL"), { target: { value: "git@github.com:acme/storefront.git" } });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    expect((await screen.findByText(/Adding storefront/)).className.split(" ")).toContain("break-words");
    expect(screen.queryByLabelText("What should Claude work on?")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "settings arrive" }));
    const steps = await screen.findByRole("list", { name: "Getting started" });
    const [, , repo, task] = within(steps).getAllByRole("listitem");
    expect(repo.getAttribute("aria-current")).toBeNull();
    expect(within(repo).getByText("storefront")).toBeDefined();
    expect(task.getAttribute("aria-current")).toBe("step");
    expect(promptBox()).toBe(document.activeElement);
    expect((screen.getByRole("radio", { name: "storefront" }) as HTMLInputElement).checked).toBe(true);
    expect(screen.queryByLabelText("Repo URL")).toBeNull();
  });

  it("opens on the task when the fleet already has a project, with the repo ticked", async () => {
    await renderApp(<Harness />);

    const [, , repo, task] = within(screen.getByRole("list", { name: "Getting started" })).getAllByRole("listitem");
    expect(within(repo).getByRole("heading").textContent).toBe("Pick a repo (done)");
    expect(task.getAttribute("aria-current")).toBe("step");
    expect(screen.queryByLabelText("Repo URL")).toBeNull();
    expect(promptBox()).toBe(document.activeElement);
  });

  it("has every option on the page, with no second form behind it, and teaches the states a task shows", async () => {
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: "Fix the login redirect." } });
    expect(screen.queryByRole("button", { name: "More options" })).toBeNull();

    const states = screen.getByRole("list", { name: "What you will see" });
    expect(within(states).getAllByRole("listitem").map((i) => i.querySelector("[data-glyph]")?.getAttribute("data-glyph"))).toEqual(["working", "waiting", "ready"]);
  });
});

describe("a start's outcome in view", () => {
  afterEach(() => {
    delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
  });

  it("brings what went wrong into view, so a phone that cannot show the whole box still sees why Start did nothing", async () => {
    const scrolled = vi.fn();
    Element.prototype.scrollIntoView = function (this: Element, options?: boolean | ScrollIntoViewOptions) {
      scrolled(this, options);
    };
    mockFetch(json(500, { error: "git fetch failed: ERROR: Repository not found.", reason: "git_fetch" }));
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: "Tidy the README" } });
    fireEvent.click(start());

    const alert = await screen.findByRole("alert");
    await waitFor(() => expect(scrolled).toHaveBeenCalledWith(alert, { block: "nearest" }));
  });

  it("drops a failed start's words once another project is picked, so they never name a repo that was not the one tried", async () => {
    mockFetch(json(500, { error: "git fetch failed: ERROR: Repository not found.", reason: "git_fetch" }));
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: "Tidy the README" } });
    fireEvent.click(start());
    expect((await screen.findByRole("alert")).textContent).toMatch(/could not fetch the repo of demo/);

    fireEvent.click(screen.getByRole("radio", { name: "other" }));

    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
    expect(promptBox()).toHaveProperty("value", "Tidy the README");
    expect(start().disabled).toBe(false);
  });

  it("keeps a start that made its workspace on screen after another project is picked, so the board still leads to that workspace", async () => {
    mockFetch(json(201, { id: "w1" }), json(500, { error: "claude not found" }));
    await renderApp(<Harness />);

    fireEvent.change(promptBox(), { target: { value: "Fix it" } });
    fireEvent.click(start());
    await screen.findByRole("alert");

    fireEvent.click(screen.getByRole("radio", { name: "other" }));
    expect((screen.getByRole("radio", { name: "other" }) as HTMLInputElement).checked).toBe(true);
    await new Promise((r) => setTimeout(r, 50));

    const alert = screen.getByRole("alert");
    expect(alert.textContent).toMatch(/The workspace was made, but its session did not start: claude not found/);
    expect(within(alert).getByRole("button", { name: "Go to the board" })).toBeDefined();
  });
});
