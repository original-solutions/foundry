import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError, type AnyRecord, type Blockers, type Changes, type MachineStatus } from "./api";
import { ArchiveDialog } from "./Archive";
import { emptyState, fleet, withFactory, type WorkspaceView } from "./fleet";
import { dangerButton, primaryButton } from "./Modal";
import { factoryStatus, ME, OTHER, session, settings, terminal, workspace } from "./test-fixtures";
import { json, renderApp, withFleet, type Call } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const file = (path: string, added: number, removed: number, uncommitted = false) => ({
  path,
  from: null,
  status: "modified" as const,
  added,
  removed,
  uncommitted,
  patch: "",
});

const changes: Changes = {
  base: "main",
  commits: [
    { hash: "abc1234", subject: "Check the session on login" },
    { hash: "def5678", subject: "Add the login form" },
  ],
  files: [file("src/login.ts", 30, 4), file("README.md", 2, 0, true)],
};

function fixLoginFleet() {
  const records = [
    workspace(ME, "w1", "fix login"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", "working"),
    terminal(ME, "t2", "w1"),
    session(ME, "s2", "w1", "t2", "idle", { model: "sonnet" }),
    terminal(ME, "t3", "w1", "exited", { exit_code: 0 }),
  ];
  return fleet(records, settings(), { s1: { title: "fix the login bug", now: null } });
}

const fixLogin = (): WorkspaceView => fixLoginFleet()[0].workspaces[0];

function stub(read: () => Response | Promise<Response>, stop?: () => Response | Promise<Response>, pr?: () => Response | Promise<Response>): Call[] {
  const calls: Call[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      calls.push({ url, method: init.method ?? "GET", body: init.body ? JSON.parse(String(init.body)) : undefined });
      if (url === "/api/workspaces/w1/changes") return read();
      if (url === "/api/workspaces/w1/pr") return pr ? pr() : json(200, { branch: "fix-login", pushed: true, unpushed: 0, pr: null, unreachable: false });
      if (stop && url.startsWith("/api/factory/runs/") && url.endsWith("/stop")) return stop();
      throw new Error("unexpected request");
    }),
  );
  return calls;
}

const posts = (calls: Call[]) => calls.filter((c) => c.method === "POST" && !c.url.endsWith("/changes") && !c.url.endsWith("/pr"));

const studio = { id: ME, name: "studio", status: "online" as MachineStatus };
const attic = { id: OTHER, name: "attic", status: "online" as MachineStatus };
const atticOffline = { ...attic, status: "offline" as MachineStatus };
const atticUnknown = { ...attic, status: "unknown" as MachineStatus };

interface Shown {
  onClose?: () => void;
  onArchive?: (force: boolean) => void;
  machine?: typeof studio;
  held?: Blockers;
  failed?: unknown;
}

async function show({ onClose = vi.fn(), onArchive = vi.fn(), machine = studio, held, failed }: Shown = {}) {
  await renderApp(<ArchiveDialog workspace={fixLogin()} machine={machine} held={held} failed={failed} onClose={onClose} onArchive={onArchive} />);
  return screen.findByRole("dialog", { name: "Archive fix login?" });
}

const showElsewhere = (shown: Shown = {}) => show({ ...shown, machine: attic });
const showOffline = (shown: Shown = {}) => show({ ...shown, machine: atticOffline });

const unsaved: Blockers = { error: "", uncommitted: ["src/a.rs"], unpushed: ["abc123 wip"], submodules: ["vendor/x"], detached: false, factory_sessions: [] };
const reads = (calls: Call[]) => calls.filter((c) => c.url.endsWith("/changes"));

describe("ArchiveDialog", () => {
  it("shows what stays on the branch, what is lost with the worktree and what stops, before anything is archived", async () => {
    const calls = stub(() => json(200, changes));
    const dialog = await show();

    expect(dialog.textContent).toMatch(/terminals stop/);
    expect(dialog.textContent).toContain("fix-login");

    const kept = await within(dialog).findByRole("region", { name: "Kept on fix-login" });
    expect(within(kept).getByText("fix-login").classList.contains("normal-case")).toBe(true);
    expect(kept.textContent).toContain("abc1234");
    expect(kept.textContent).toContain("Check the session on login");
    expect(kept.textContent).toContain("Add the login form");

    const lost = within(dialog).getByRole("region", { name: "Lost with the worktree" });
    expect(lost.textContent).toContain("README.md");
    expect(lost.textContent).not.toContain("src/login.ts");

    const stops = within(dialog).getByRole("region", { name: "Stops" });
    expect(within(stops).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      expect.stringMatching(/opus.*fix the login bug.*Working.*mid-turn/),
      expect.stringMatching(/sonnet.*Ready/),
      expect.stringMatching(/shell.*Ended/),
    ]);
    expect(posts(calls)).toEqual([]);
  });

  it("says a held-up factory run's stage on its ended terminals, with the whole reason on hover", async () => {
    stub(() => json(200, changes));
    const reason = "gate red: make check fails on main, see the gate log";
    const records = [workspace(ME, "w1", "fix login"), terminal(ME, "t3", "w1", "exited", { exit_code: 0 })];
    const view = withFactory(fleet(records, settings()), factoryStatus("p1", {}, { "o__r__1027__2": { kind: "stuck", workspaces: ["w1"], reason } }))[0].workspaces[0];
    await renderApp(<ArchiveDialog workspace={view} machine={studio} onClose={vi.fn()} onArchive={vi.fn()} />);
    const stops = within(await screen.findByRole("dialog", { name: "Archive fix login?" })).getByRole("region", { name: "Stops" });
    expect(within(stops).getByText("Stuck · gate red: make check…").getAttribute("title")).toBe(`Stuck · ${reason}`);
  });

  it("says so when every change is committed, and when there is nothing to keep", async () => {
    stub(() => json(200, { ...changes, files: [file("src/login.ts", 30, 4)] }));
    const dialog = await show();
    expect(await within(dialog).findByText("Every change is committed.")).toBeDefined();
    expect(within(dialog).queryByRole("region", { name: "Lost with the worktree" })).toBeNull();
  });

  it("says before anything is archived that commits are not pushed, in place of every change being committed, and confirms with the danger button", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        if (url === "/api/workspaces/w1/changes") return json(200, { ...changes, files: [file("src/login.ts", 30, 4)] });
        if (url === "/api/workspaces/w1/pr") return json(200, { branch: "fix-login", pushed: true, unpushed: 2, pr: null, unreachable: false });
        throw new Error("unexpected request");
      }),
    );
    const dialog = await show();
    const kept = await within(dialog).findByRole("region", { name: "Kept on fix-login" });
    expect(await within(kept).findByText("2 commits not pushed.")).toBeDefined();
    expect(within(kept).queryByText("Every change is committed.")).toBeNull();
    expect(within(dialog).getByRole("button", { name: "Archive" }).className).toBe(dangerButton);
  });

  it("says when the branch has no commits since its base", async () => {
    stub(() => json(200, { base: "main", commits: [], files: [] }));
    const dialog = await show();
    const kept = await within(dialog).findByRole("region", { name: "Kept on fix-login" });
    await waitFor(() => expect(kept.textContent).toMatch(/No commits since main/));
  });

  it("confirms with the shared danger button while work would be lost or cut, and the shared primary one otherwise", async () => {
    stub(() => json(200, changes));
    let dialog = await show();
    expect(await within(dialog).findByText("README.md")).toBeDefined();
    expect(within(dialog).getByRole("button", { name: "Archive" }).className).toBe(dangerButton);
    cleanup();

    stub(() => json(200, { ...changes, files: [file("src/login.ts", 30, 4)] }));
    const quiet = fleet([workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle")], settings())[0].workspaces[0];
    await renderApp(<ArchiveDialog workspace={quiet} machine={studio} onClose={vi.fn()} onArchive={vi.fn()} />);
    dialog = await screen.findByRole("dialog", { name: "Archive fix login?" });
    expect(await within(dialog).findByText("Every change is committed.")).toBeDefined();
    expect(within(dialog).getByRole("button", { name: "Archive" }).className).toBe(primaryButton);
  });

  it("still archives when its changes cannot be read, and says they could not be", async () => {
    const onArchive = vi.fn();
    stub(() => Promise.reject(new TypeError("Failed to fetch")));
    const dialog = await show({ onArchive });
    expect(await within(dialog).findByText(/^Could not read its changes: /)).toBeDefined();
    fireEvent.click(within(dialog).getByRole("button", { name: "Archive" }));
    expect(onArchive).toHaveBeenCalledWith(false);
  });

  it("says in what stays on the branch why the daemon could not read its changes", async () => {
    const why = "workspace w1's folder is no longer a git worktree of its project; archive it to remove the folder";
    stub(() => json(404, { error: why }));
    const dialog = await show();
    const kept = within(dialog).getByRole("region", { name: "Kept on fix-login" });
    await waitFor(() => expect(kept.textContent).toContain(why));
    expect(kept.textContent).not.toMatch(/can.t be read from here/);
  });

  it("says the daemon's reason in what stays on the branch for any refused read, not only a 404", async () => {
    stub(() => json(500, { error: "git broke" }));
    const dialog = await show();
    const kept = within(dialog).getByRole("region", { name: "Kept on fix-login" });
    await waitFor(() => expect(kept.textContent).toContain("git broke."));
    expect(kept.textContent).not.toMatch(/can.t be read from here/);
  });

  for (const [what, answer] of [
    ["a refused read", () => json(500, { error: "git broke" })],
    ["a read that never arrives", () => Promise.reject(new TypeError("Failed to fetch"))],
  ] as const) {
    it(`says it could not check what would be lost after ${what}, and offers Archive as the risky choice`, async () => {
      const onArchive = vi.fn();
      stub(answer);
      const dialog = await show({ onArchive });
      const kept = within(dialog).getByRole("region", { name: "Kept on fix-login" });
      await waitFor(() => expect(kept.textContent).toMatch(/^Kept on fix-loginCould not read its changes: .+\. Anything not committed is lost with the worktree\.$/));
      const archive = within(dialog).getByRole("button", { name: "Archive" });
      expect(archive.className).toBe(dangerButton);
      fireEvent.click(archive);
      expect(onArchive).toHaveBeenCalledWith(false);
    });
  }

  for (const [what, answer] of [
    ["a refused read", () => json(500, { error: "git broke" })],
    ["a read that never arrives", () => Promise.reject(new TypeError("Failed to fetch"))],
  ] as const) {
    it(`says it could not check what is not pushed after ${what} of the branch's push state, and offers Archive as the risky choice`, async () => {
      const onArchive = vi.fn();
      vi.stubGlobal(
        "fetch",
        vi.fn(async (url: string) => {
          if (url === "/api/workspaces/w1/changes") return json(200, { ...changes, files: [file("src/login.ts", 30, 4)] });
          if (url === "/api/workspaces/w1/pr") return answer();
          throw new Error("unexpected request");
        }),
      );
      const dialog = await show({ onArchive });
      const kept = within(dialog).getByRole("region", { name: "Kept on fix-login" });
      expect((await within(kept).findByText(/^Could not check what is not pushed: .+\.$/)).className).toContain("text-amber-300");
      expect(within(kept).queryByText("Every change is committed.")).toBeNull();
      const archive = within(dialog).getByRole("button", { name: "Archive" });
      expect(archive.className).toBe(dangerButton);
      fireEvent.click(archive);
      expect(onArchive).toHaveBeenCalledWith(false);
    });
  }

  it("asks for an archive without force once confirmed, and sends nothing itself", async () => {
    const onArchive = vi.fn();
    const calls = stub(() => json(200, changes));
    const dialog = await show({ onArchive });

    fireEvent.click(within(dialog).getByRole("button", { name: "Archive" }));

    expect(onArchive).toHaveBeenCalledWith(false);
    expect(posts(calls)).toEqual([]);
  });

  it("says why it cannot check a workspace whose folder is no longer a git worktree, and still lists its unpushed commits", async () => {
    const onArchive = vi.fn();
    stub(() => json(200, changes));
    const dialog = await show({ onArchive, held: { error: "", uncommitted: [], unpushed: ["abc123 wip"], submodules: [], detached: true, factory_sessions: [] } });

    const held = within(dialog).getByRole("region", { name: "Archiving now would lose this work" });
    expect(held.textContent).toContain("Its folder is no longer a git worktree, so what is in it can't be checked. Archive anyway deletes the folder; branch fix-login stays.");
    expect(within(held).getByText("fix-login").tagName).toBe("CODE");
    expect(held.textContent).toContain("abc123 wip");

    fireEvent.click(within(dialog).getByRole("button", { name: "Archive anyway" }));
    expect(onArchive).toHaveBeenCalledWith(true);
  });

  it("lists what held the archive up and asks to archive anyway with force", async () => {
    const onArchive = vi.fn();
    stub(() => json(200, changes));
    const dialog = await show({ onArchive, held: unsaved });

    const held = within(dialog).getByRole("region", { name: "Archiving now would lose this work" });
    expect(held.textContent).toContain("src/a.rs");
    expect(held.textContent).toContain("abc123 wip");
    expect(held.textContent).toContain("vendor/x");
    expect(held.textContent).not.toMatch(/no longer a git worktree/);
    expect(held.textContent).not.toMatch(/factory build/);
    expect(within(dialog).queryByRole("button", { name: "Archive" })).toBeNull();
    expect(within(dialog).getByRole("button", { name: "Archive anyway" }).className).toBe(dangerButton);

    fireEvent.click(within(dialog).getByRole("button", { name: "Archive anyway" }));

    expect(onArchive).toHaveBeenCalledWith(true);
  });

  it("names an uncommitted file once, under what the archive was held up for, and drops Lost with the worktree when that was its only file", async () => {
    stub(() => json(200, changes));
    const dialog = await show({ held: { ...unsaved, uncommitted: ["README.md", "src/a.rs"] } });

    await waitFor(() => expect(within(dialog).getByRole("region", { name: /^Kept on/ }).textContent).toContain("abc1234"));
    expect(within(dialog).queryByRole("region", { name: "Lost with the worktree" })).toBeNull();
    const held = within(dialog).getByRole("region", { name: "Archiving now would lose this work" });
    expect(held.textContent).toContain("README.md");
    expect(held.textContent).toContain("src/a.rs");
    expect(dialog.textContent?.split("README.md")).toHaveLength(2);
  });

  it("keeps an uncommitted file the archive was not held up for under Lost with the worktree", async () => {
    stub(() => json(200, changes));
    const dialog = await show({ held: unsaved });

    const lost = await within(dialog).findByRole("region", { name: "Lost with the worktree" });
    expect(lost.textContent).toContain("README.md");
  });

  it("says a factory build runs in the workspace when one held the archive up, and archives anyway with force", async () => {
    const onArchive = vi.fn();
    stub(() => json(200, changes));
    const dialog = await show({ onArchive, held: { error: "", uncommitted: [], unpushed: [], submodules: [], detached: false, factory_sessions: ["s9"] } });

    const held = within(dialog).getByRole("region", { name: "Archiving now would lose this work" });
    expect(held.textContent).toContain("A factory build is running here. Archiving ends it.");
    expect(within(dialog).getByRole("button", { name: "Archive anyway" }).className).toBe(dangerButton);

    fireEvent.click(within(dialog).getByRole("button", { name: "Archive anyway" }));

    expect(onArchive).toHaveBeenCalledWith(true);
  });

  it("says why the archive failed, and archives again from there", async () => {
    const onArchive = vi.fn();
    stub(() => json(200, changes));
    const dialog = await show({ onArchive, failed: new ApiError("disk on fire", 500) });

    expect(within(dialog).getByRole("alert").textContent).toBe("Could not archive fix login: disk on fire.");
    fireEvent.click(within(dialog).getByRole("button", { name: "Archive" }));
    expect(onArchive).toHaveBeenCalledWith(false);
  });

  describe("for a workspace on another machine", () => {
    it("reads its changes and its pull request through the owner and shows what would be lost, as for this machine's workspace", async () => {
      const calls = stub(
        () => json(200, changes),
        undefined,
        () => json(200, { branch: "fix-login", pushed: true, unpushed: 2, pr: null, unreachable: false }),
      );
      const dialog = await showElsewhere();

      const kept = await within(dialog).findByRole("region", { name: "Kept on fix-login" });
      await waitFor(() => expect(kept.textContent).toContain("Check the session on login"));
      expect(kept.textContent).toContain("abc1234");
      await waitFor(() => expect(kept.textContent).toContain("2 commits not pushed."));
      expect(kept.textContent).not.toMatch(/can.t be read from here/);
      expect(within(dialog).getByRole("region", { name: "Lost with the worktree" }).textContent).toContain("README.md");
      expect(within(dialog).getByRole("button", { name: "Archive" }).className).toBe(dangerButton);
      expect(reads(calls)).toHaveLength(1);
      expect(calls.filter((c) => c.url === "/api/workspaces/w1/pr")).toHaveLength(1);
      expect(posts(calls)).toEqual([]);
    });

    it("asks the owner when its status is not known, as the Changes sheet does", async () => {
      const calls = stub(() => json(200, changes));
      const dialog = await show({ machine: atticUnknown });
      const kept = await within(dialog).findByRole("region", { name: "Kept on fix-login" });
      await waitFor(() => expect(kept.textContent).toContain("Check the session on login"));
      expect(within(dialog).getByRole("region", { name: "Lost with the worktree" }).textContent).toContain("README.md");
      expect(reads(calls)).toHaveLength(1);
      expect(calls.filter((c) => c.url === "/api/workspaces/w1/pr")).toHaveLength(1);
    });

    it("says it could not read its changes when the read through the owner fails, and offers Archive as the risky choice", async () => {
      const onArchive = vi.fn();
      stub(() => json(502, { error: "attic did not answer" }));
      const dialog = await showElsewhere({ onArchive });
      const kept = within(dialog).getByRole("region", { name: "Kept on fix-login" });
      await waitFor(() => expect(kept.textContent).toContain("Could not read its changes: attic did not answer."));
      expect(kept.textContent).not.toMatch(/can.t be read from here/);
      const archive = within(dialog).getByRole("button", { name: "Archive" });
      expect(archive.className).toBe(dangerButton);
      fireEvent.click(archive);
      expect(onArchive).toHaveBeenCalledWith(false);
    });

    it("lists what the owner held the archive up for beside what it read, and asks to archive anyway with force", async () => {
      const onArchive = vi.fn();
      const calls = stub(() => json(200, changes));
      const dialog = await showElsewhere({ onArchive, held: unsaved });

      const held = within(dialog).getByRole("region", { name: "Archiving now would lose this work" });
      expect(held.textContent).toContain("src/a.rs");
      expect(held.textContent).toContain("abc123 wip");
      expect(held.textContent).toContain("vendor/x");
      await waitFor(() => expect(within(dialog).getByRole("region", { name: "Lost with the worktree" }).textContent).toContain("README.md"));

      fireEvent.click(within(dialog).getByRole("button", { name: "Archive anyway" }));

      expect(onArchive).toHaveBeenCalledWith(true);
      expect(reads(calls)).toHaveLength(1);
    });
  });

  describe("for a workspace on a machine that is offline", () => {
    it("reads no changes, says the owner lists what would be lost, and still lists what stops", async () => {
      const calls = stub(() => json(200, changes));
      const dialog = await showOffline();

      const kept = within(dialog).getByRole("region", { name: "Kept on fix-login" });
      expect(kept.textContent).toBe("Kept on fix-loginIts changes can't be read from here. attic lists any work that would be lost before it archives.");
      expect(within(dialog).queryByRole("region", { name: "Lost with the worktree" })).toBeNull();
      const stops = within(dialog).getByRole("region", { name: "Stops" });
      expect(within(stops).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
        expect.stringMatching(/opus.*fix the login bug.*Working.*mid-turn/),
        expect.stringMatching(/sonnet.*Ready/),
        expect.stringMatching(/shell.*Ended/),
      ]);
      await new Promise((resolve) => setTimeout(resolve, 20));
      expect(calls).toEqual([]);
    });

    it("lists what the owner held the archive up for and asks to archive anyway with force", async () => {
      const onArchive = vi.fn();
      const calls = stub(() => json(200, changes));
      const dialog = await showOffline({ onArchive, held: unsaved });

      const held = within(dialog).getByRole("region", { name: "Archiving now would lose this work" });
      expect(held.textContent).toContain("src/a.rs");
      expect(held.textContent).toContain("abc123 wip");
      expect(held.textContent).toContain("vendor/x");

      fireEvent.click(within(dialog).getByRole("button", { name: "Archive anyway" }));

      expect(onArchive).toHaveBeenCalledWith(true);
      expect(calls).toEqual([]);
    });
  });

  describe("for a workspace a live factory run builds in", () => {
    const RUN = "original-solutions__foundry__524__1";
    const built = (step = "building") => {
      const status = factoryStatus("p1", { [RUN]: ["w1"] });
      status.p1.runs[0].step = step;
      return withFactory(fixLoginFleet(), status)[0].workspaces[0];
    };
    const showBuilt = async ({ onClose = vi.fn(), onArchive = vi.fn(), held, failed, view = built() }: Shown & { view?: WorkspaceView } = {}) => {
      await renderApp(<ArchiveDialog workspace={view} machine={studio} held={held} failed={failed} onClose={onClose} onArchive={onArchive} />);
      return screen.findByRole("dialog", { name: "Archive fix login?" });
    };

    it("opens with the factory part above everything else, naming the run's issue and stage, with Leave it running focused", async () => {
      const calls = stub(() => json(200, changes));
      const dialog = await showBuilt({ view: built("pr-open") });

      const regions = within(dialog).getAllByRole("region");
      const factory = within(dialog).getByRole("region", { name: "Factory run" });
      expect(regions[0]).toBe(factory);
      const issue = within(factory).getByRole("link", { name: "#524" });
      expect(issue.getAttribute("href")).toBe("https://github.com/original-solutions/foundry/issues/524");
      expect(factory.textContent).toContain("Waiting for merge");
      expect(factory.textContent).toContain(
        "The factory is still running this. It ends the session and archives this workspace itself after the run's gate passes, or when the run ends. You don't need to archive it.",
      );

      const leave = within(dialog).getByRole("button", { name: "Leave it running" });
      expect(leave.className).toBe(primaryButton);
      await waitFor(() => expect(document.activeElement).toBe(leave));
      expect(posts(calls)).toEqual([]);
    });

    it("starts no archive from any button of its first view, and Leave it running closes it", async () => {
      const onClose = vi.fn();
      const onArchive = vi.fn();
      const calls = stub(() => json(200, changes));
      const dialog = await showBuilt({ onClose, onArchive });

      expect(within(dialog).queryByRole("button", { name: "Archive" })).toBeNull();
      expect(within(dialog).queryByRole("button", { name: "Archive anyway" })).toBeNull();
      expect(within(dialog).queryByRole("button", { name: "End the run and archive" })).toBeNull();
      expect(within(dialog).queryByRole("button", { name: "Cancel" })).toBeNull();
      expect(within(dialog).getByRole("button", { name: "Archive anyway…" }).className).not.toMatch(/border/);

      fireEvent.click(within(dialog).getByRole("button", { name: "Leave it running" }));
      expect(onClose).toHaveBeenCalled();
      expect(onArchive).not.toHaveBeenCalled();
      expect(posts(calls)).toEqual([]);
    });

    it("shows End the run and archive only once Archive anyway… is pressed, saying what the run does next, and sends one unforced archive", async () => {
      const onArchive = vi.fn();
      const calls = stub(() => json(200, changes));
      const dialog = await showBuilt({ onArchive });

      fireEvent.click(within(dialog).getByRole("button", { name: "Archive anyway…" }));

      const factory = within(dialog).getByRole("region", { name: "Factory run" });
      const next =
        "Archiving ends the factory's session. While the session is still at work, before it has reported its pull request, the factory resumes the run in a new workspace from its open pull request, or from its branch once that is pushed, and otherwise starts it again from the base; once it has used its resumes, it sends the run stuck instead. After the session has reported its pull request, as while the gate or the checks run, the run goes stuck and waits for you, since no session is left to send a failure back to; only a gate that has already passed still marks the pull request ready when its checks pass.";
      expect(within(factory).getByText(next)).toBeDefined();
      await waitFor(() => expect(document.activeElement).toBe(within(factory).getByText(next)));
      expect(onArchive).not.toHaveBeenCalled();
      const end = within(dialog).getByRole("button", { name: "End the run and archive" });
      expect(end.className).toBe(dangerButton);
      expect(within(dialog).getByRole("button", { name: "Leave it running" })).toBeDefined();

      fireEvent.click(end);
      expect(onArchive).toHaveBeenCalledTimes(1);
      expect(onArchive).toHaveBeenCalledWith(false);
      expect(posts(calls)).toEqual([]);
    });

    it("stops the run instead, as the Factory view's Stop does, once its confirm is pressed", async () => {
      const onArchive = vi.fn();
      const calls = stub(
        () => json(200, changes),
        () => json(200, { stopped: true, already: false, message: "Stop recorded for #524." }),
      );
      const dialog = await showBuilt({ onArchive });

      fireEvent.click(within(dialog).getByRole("button", { name: "Stop the run instead" }));
      expect(within(dialog).getByText("Stop run #524? It goes stuck on the holder's next pass.")).toBeDefined();
      expect(posts(calls)).toEqual([]);

      fireEvent.click(within(dialog).getByRole("button", { name: "Stop the run" }));
      expect(await within(dialog).findByText("Stop recorded for #524.")).toBeDefined();
      expect(posts(calls)).toEqual([{ url: `/api/factory/runs/${RUN}/stop`, method: "POST", body: undefined }]);
      expect(onArchive).not.toHaveBeenCalled();
    });

    async function showThen(first: WorkspaceView, onArchive = vi.fn()) {
      let swap: (next: WorkspaceView) => void = () => {};
      function Shown() {
        const [view, setView] = useState(first);
        swap = setView;
        return <ArchiveDialog workspace={view} machine={studio} onClose={vi.fn()} onArchive={onArchive} />;
      }
      await renderApp(<Shown />);
      const dialog = await screen.findByRole("dialog", { name: "Archive fix login?" });
      return { dialog, swap: (next: WorkspaceView) => act(() => swap(next)) };
    }

    it("shows Stop pending in place of Stop the run instead once the stop is accepted, until the run is no longer live", async () => {
      stub(
        () => json(200, changes),
        () => json(200, { stopped: true, already: false, message: "Stop recorded for #524." }),
      );
      const { dialog, swap } = await showThen(built());
      fireEvent.click(within(dialog).getByRole("button", { name: "Stop the run instead" }));
      fireEvent.click(within(dialog).getByRole("button", { name: "Stop the run" }));

      expect(await within(dialog).findByText("Stop pending")).toBeDefined();
      expect(within(dialog).queryByRole("button", { name: "Stop the run instead" })).toBeNull();
      expect(within(dialog).queryByRole("button", { name: "Stop the run" })).toBeNull();

      const stuck = withFactory(fixLoginFleet(), factoryStatus("p1", {}, { [RUN]: { kind: "stuck", workspaces: ["w1"], reason: "stopped by hand" } }))[0].workspaces[0];
      swap(stuck);
      expect(within(dialog).queryByText("Stop pending")).toBeNull();
      expect(within(dialog).getByRole("region", { name: "Factory run" }).textContent).toContain("The run is no longer live");
    });

    it("says so, and offers only Close in Leave it running's place, when the run is stopped, held up or gone while it is open", async () => {
      const stuck = withFactory(fixLoginFleet(), factoryStatus("p1", {}, { [RUN]: { kind: "stuck", workspaces: ["w1"], reason: "stopped by hand" } }))[0].workspaces[0];
      for (const next of [stuck, fixLogin()]) {
        const onArchive = vi.fn();
        stub(() => json(200, changes));
        const { dialog, swap } = await showThen(built(), onArchive);
        fireEvent.click(within(dialog).getByRole("button", { name: "Archive anyway…" }));
        swap(next);

        const factory = within(dialog).getByRole("region", { name: "Factory run" });
        if (next === stuck) expect(factory.textContent).toContain("Stuck · stopped by hand");
        expect(factory.textContent).toContain("The run is no longer live, so the factory no longer looks after this workspace. Close this and archive it again to see what archiving does now.");
        expect(factory.textContent).not.toMatch(/still running|resumes the run/);
        expect(within(dialog).queryByRole("button", { name: "Stop the run instead" })).toBeNull();
        expect(within(dialog).queryByRole("button", { name: "Archive anyway…" })).toBeNull();
        expect(within(dialog).queryByRole("button", { name: "End the run and archive" })).toBeNull();
        expect(within(dialog).queryByRole("button", { name: "Leave it running" })).toBeNull();
        expect(within(dialog).queryByRole("button", { name: "Archive" })).toBeNull();
        expect(within(dialog).getByRole("button", { name: "Close" }).className).toBe(primaryButton);
        expect(onArchive).not.toHaveBeenCalled();
        cleanup();
      }
    });

    it("keeps the run live while its project's factory status is not known again, as after a resend of the fleet", async () => {
      stub(() => json(200, changes));
      const { dialog, swap } = await showThen(built());
      swap({ ...fixLogin(), statusUnknown: true });

      const factory = within(dialog).getByRole("region", { name: "Factory run" });
      expect(factory.textContent).toContain("The factory is still running this.");
      expect(factory.textContent).toContain("Building");
      expect(factory.textContent).not.toMatch(/no longer live/);
      expect(within(dialog).getByRole("button", { name: "Leave it running" })).toBeDefined();
      expect(within(dialog).getByRole("button", { name: "Stop the run instead" })).toBeDefined();
      expect(within(dialog).queryByRole("button", { name: "Archive" })).toBeNull();
    });

    it("keeps a run it last saw stopped or gone no longer live while the factory status is not known again", async () => {
      const stuck = withFactory(fixLoginFleet(), factoryStatus("p1", {}, { [RUN]: { kind: "stuck", workspaces: ["w1"], reason: "stopped by hand" } }))[0].workspaces[0];
      for (const seen of [stuck, fixLogin()]) {
        stub(() => json(200, changes));
        const { dialog, swap } = await showThen(built());
        swap(seen);
        swap({ ...fixLogin(), statusUnknown: true });

        const factory = within(dialog).getByRole("region", { name: "Factory run" });
        expect(factory.textContent).toMatch(/The run is no longer live/);
        expect(factory.textContent).not.toMatch(/still running|Building/);
        if (seen === stuck) expect(factory.textContent).toContain("Stuck · stopped by hand");
        expect(within(dialog).queryByRole("button", { name: "Stop the run instead" })).toBeNull();
        expect(within(dialog).queryByRole("button", { name: "Archive anyway…" })).toBeNull();
        expect(within(dialog).getByRole("button", { name: "Close" })).toBeDefined();
        cleanup();
      }
    });

    it("asks first once a live run shows up while it is open, as when the factory status arrives late", async () => {
      stub(() => json(200, changes));
      const { dialog, swap } = await showThen({ ...fixLogin(), statusUnknown: true });
      expect(within(dialog).getByRole("button", { name: "Archive" })).toBeDefined();
      swap(built());

      expect(within(dialog).getByRole("region", { name: "Factory run" })).toBeDefined();
      expect(within(dialog).getByRole("button", { name: "Leave it running" })).toBeDefined();
      expect(within(dialog).queryByRole("button", { name: "Archive" })).toBeNull();
    });

    it("gives today's dialog back when the archive it sent failed, and archives again from there", async () => {
      const onArchive = vi.fn();
      stub(() => json(200, changes));
      const dialog = await showBuilt({ onArchive, failed: new ApiError("disk on fire", 500) });

      expect(within(dialog).queryByRole("region", { name: "Factory run" })).toBeNull();
      expect(within(dialog).queryByRole("button", { name: "Leave it running" })).toBeNull();
      expect(within(dialog).getByRole("alert").textContent).toBe("Could not archive fix login: disk on fire.");
      fireEvent.click(within(dialog).getByRole("button", { name: "Archive" }));
      expect(onArchive).toHaveBeenCalledWith(false);
    });

    it("comes back from the machine's hold as today, and Archive anyway there forces it", async () => {
      const onArchive = vi.fn();
      stub(() => json(200, changes));
      const dialog = await showBuilt({ onArchive, held: { error: "", uncommitted: [], unpushed: [], submodules: [], detached: false, factory_sessions: ["s9"] } });

      const held = within(dialog).getByRole("region", { name: "Archiving now would lose this work" });
      expect(held.textContent).toContain("A factory build is running here. Archiving ends it.");
      fireEvent.click(within(dialog).getByRole("button", { name: "Archive anyway" }));
      expect(onArchive).toHaveBeenCalledWith(true);
    });

    it("gives today's dialog to a held-up run's workspace, a live run's gate workspace, one whose factory status has not arrived, and one with no run", async () => {
      for (const view of [
        withFactory(fixLoginFleet(), factoryStatus("p1", {}, { [RUN]: { kind: "stuck", workspaces: ["w1"] } }))[0].workspaces[0],
        { ...built(), factory: { ...built().factory!, gate: true as const, unlisted: true as const } },
        withFactory(fixLoginFleet(), factoryStatus("p1", {}, { [RUN]: { kind: "needs_info", workspaces: ["w1"] } }))[0].workspaces[0],
        { ...fixLogin(), statusUnknown: true as const },
        fixLogin(),
      ]) {
        const onArchive = vi.fn();
        stub(() => json(200, changes));
        const dialog = await showBuilt({ onArchive, view });
        expect(within(dialog).queryByRole("region", { name: "Factory run" })).toBeNull();
        expect(within(dialog).queryByRole("button", { name: "Leave it running" })).toBeNull();
        expect(within(dialog).getByRole("button", { name: "Cancel" })).toBeDefined();
        fireEvent.click(within(dialog).getByRole("button", { name: "Archive" }));
        expect(onArchive).toHaveBeenCalledWith(false);
        cleanup();
      }
    });
  });

  it("sends nothing on Cancel", async () => {
    const onClose = vi.fn();
    const onArchive = vi.fn();
    const calls = stub(() => json(200, changes));
    const dialog = await show({ onClose, onArchive });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(onClose).toHaveBeenCalled();
    expect(onArchive).not.toHaveBeenCalled();
    expect(posts(calls)).toEqual([]);
  });
});

describe("the Archive dialog of a workspace with a session that can be resumed", () => {
  const RESUMABLE = "Its sessions can be resumed for 7 days. Uncommitted files are still lost.";

  async function showWith(conversation: string, run?: string) {
    stub(() => json(200, changes));
    const records = [
      workspace(ME, "w1", "fix login"),
      terminal(ME, "t1", "w1"),
      { ...session(ME, "s1", "w1", "t1", "working"), body: { ...session(ME, "s1", "w1", "t1", "working").body, conversation, ...(run && { run }) } } as AnyRecord,
    ];
    await renderApp(
      withFleet(<ArchiveDialog workspace={fixLogin()} machine={studio} onClose={vi.fn()} onArchive={vi.fn()} />, {
        state: { ...emptyState, synced: true, records },
      }),
    );
    const dialog = await screen.findByRole("dialog", { name: "Archive fix login?" });
    await within(dialog).findByRole("region", { name: "Kept on fix-login" });
    return dialog;
  }

  it("says its sessions can be resumed for 7 days under the lists", async () => {
    const dialog = await showWith("c1");
    const note = within(dialog).getByText(RESUMABLE);
    const stops = within(dialog).getByRole("region", { name: "Stops" });
    expect(stops.compareDocumentPosition(note) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("says nothing of resuming when no session in it has a conversation", async () => {
    const dialog = await showWith("");
    expect(dialog.textContent).not.toMatch(/resumed/);
  });

  describe("factory build session", () => {
    it("says nothing of resuming a session a factory run started", async () => {
      const dialog = await showWith("c1", "o__r__12__1");
      expect(dialog.textContent).not.toMatch(/resumed/);
    });
  });
});
