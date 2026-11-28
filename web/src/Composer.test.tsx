import { Link, useRouterState } from "@tanstack/react-router";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Project } from "./api";
import { Composer, useCreateWorkspace } from "./Composer";
import { resetComposerDrafts, useComposerDraft } from "./composerDraft";
import { FactoryContext } from "./factory";
import { emptyState } from "./fleet";
import { SettingsProjects } from "./SettingsProjects";
import { settings } from "./test-fixtures";
import { json, mockFetch, pageProps, renderApp } from "./test-utils";

afterEach(() => {
  vi.unstubAllGlobals();
  resetComposerDrafts();
});

const demo = { id: "p1", name: "demo", repo: "/tmp/demo.git" };
const api = { id: "p9", name: "api", repo: "git@github.com:o/api.git" };

/**
 * The task box as a page holds it, with the projects the settings hold. "Settings arrive" stands in
 * for `/api/events` sending settings that hold `api` too.
 */
function Harness({ initial, onLeave, onCreated = () => {} }: { initial: Project[]; onLeave?: () => void; onCreated?: (session: string) => void }) {
  const launch = useCreateWorkspace();
  const [projects, setProjects] = useState(initial);
  return (
    <>
      <button type="button" onClick={() => setProjects([...initial, api])}>
        Settings arrive
      </button>
      <Composer mode="page" id="task" projects={projects} workspaces={[]} launch={launch} onCreated={onCreated} onLeave={onLeave} doneLabel="Close" />
    </>
  );
}

const taskBox = () => document.getElementById("task") as HTMLTextAreaElement;
const radio = (name: string) => screen.getByRole("radio", { name }) as HTMLInputElement;

describe("Composer projects", () => {
  it("shows each project with its face, the one its workspaces carry everywhere", async () => {
    await renderApp(<Harness initial={[demo, api]} />);
    const radio = screen.getByRole("radio", { name: "api" });
    expect(radio.closest("label")?.querySelector("[title='api']")?.textContent).toBe("AP");
  });

  it("offers to add a project when there are none, as a link to Settings → Projects", async () => {
    await renderApp(<Harness initial={[]} />);

    expect(screen.getByText(/No projects yet/)).toBeDefined();
    expect(screen.getByRole("link", { name: "Add a project" }).getAttribute("href")).toBe("/settings/projects");
  });

  it("shows the Projects link in the options row with no projects, and after the project radios when there are some, going to Settings → Projects", async () => {
    const { unmount } = await renderApp(<Harness initial={[]} />);
    expect(screen.getByRole("link", { name: "Projects" }).getAttribute("href")).toBe("/settings/projects");
    unmount();

    await renderApp(<Harness initial={[demo]} />);
    const radios = screen.getByRole("radiogroup", { name: "Project" });
    const control = screen.getByRole("link", { name: "Projects" });
    expect(radios.compareDocumentPosition(control) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(control.getAttribute("href")).toBe("/settings/projects");
  });

  it("tells the page it is leaving when either link is followed", async () => {
    const left = vi.fn();
    const { unmount } = await renderApp(<Harness initial={[demo]} onLeave={left} />);
    fireEvent.click(screen.getByRole("link", { name: "Projects" }));
    await waitFor(() => expect(left).toHaveBeenCalledTimes(1));
    unmount();

    await renderApp(<Harness initial={[]} onLeave={left} />);
    fireEvent.click(screen.getByRole("link", { name: "Add a project" }));
    await waitFor(() => expect(left).toHaveBeenCalledTimes(2));
  });
});

describe("Composer draft", () => {
  /** The task box at `/`, and Settings → Projects anywhere else, so the box really leaves the screen and comes back. */
  function Trip({ initial }: { initial: Project[] }) {
    const path = useRouterState({ select: (s) => s.location.pathname });
    const [projects, setProjects] = useState(initial);
    return (
      <FactoryContext.Provider value={{}}>
        <output aria-label="Path">{path}</output>
        <button type="button" onClick={() => setProjects([...initial, api])}>
          Settings arrive
        </button>
        {path === "/" ? (
          <Harness initial={projects} />
        ) : (
          <>
            <Link to="/">Back</Link>
            <SettingsProjects {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ projects }) } })} />
          </>
        )}
      </FactoryContext.Provider>
    );
  }
  const path = () => screen.getByRole("status", { name: "Path" }).textContent;

  it("keeps a typed task and a chosen project through a trip to /settings/projects and back", async () => {
    mockFetch();
    await renderApp(<Trip initial={[demo, api]} />);
    fireEvent.change(taskBox(), { target: { value: "Fix the login redirect" } });
    fireEvent.click(radio("api"));
    fireEvent.change(screen.getByLabelText("Base"), { target: { value: "develop" } });

    fireEvent.click(screen.getByRole("link", { name: "Projects" }));
    await waitFor(() => expect(path()).toBe("/settings/projects"));
    expect(document.getElementById("task")).toBeNull();
    fireEvent.click(screen.getByRole("link", { name: "Back" }));
    await waitFor(() => expect(path()).toBe("/"));

    expect(taskBox().value).toBe("Fix the login redirect");
    expect(radio("api").checked).toBe(true);
    expect(radio("demo").checked).toBe(false);
    expect((screen.getByLabelText("Base") as HTMLInputElement).value).toBe("develop");
  });

  it("chooses a project added in Settings when the box is back and the project has arrived", async () => {
    mockFetch(json(201, { id: "p9" }));
    await renderApp(<Trip initial={[demo]} />);
    expect(radio("demo").checked).toBe(true);

    fireEvent.click(screen.getByRole("link", { name: "Projects" }));
    await waitFor(() => expect(path()).toBe("/settings/projects"));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "api" } });
    fireEvent.change(screen.getByLabelText("Repo URL"), { target: { value: "git@github.com:o/api.git" } });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() => expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe(""));
    fireEvent.click(screen.getByRole("button", { name: "Settings arrive" }));
    fireEvent.click(screen.getByRole("link", { name: "Back" }));
    await waitFor(() => expect(path()).toBe("/"));

    expect(radio("api").checked).toBe(true);
    expect(radio("demo").checked).toBe(false);
  });

  it("clears the draft when a task starts, so the next opening is empty", async () => {
    mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    const created = vi.fn();
    function Probe() {
      return <output aria-label="Kept">{useComposerDraft("task")[0].task}</output>;
    }
    await renderApp(
      <>
        <Probe />
        <Harness initial={[demo]} onCreated={created} />
      </>,
    );
    fireEvent.change(taskBox(), { target: { value: "Fix it" } });
    expect(screen.getByRole("status", { name: "Kept" }).textContent).toBe("Fix it");
    fireEvent.keyDown(taskBox(), { key: "Enter", metaKey: true });

    await waitFor(() => expect(created).toHaveBeenCalledWith("s9", null));
    expect(screen.getByRole("status", { name: "Kept" }).textContent).toBe("");
    expect(taskBox().value).toBe("");
  });

  it("opens on a task it is given, over nothing kept, and keeps what is typed after", async () => {
    function Open({ task }: { task?: string }) {
      const launch = useCreateWorkspace();
      return <Composer mode="page" id="task" projects={[demo]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Close" initialTask={task} />;
    }
    const { unmount } = await renderApp(<Open task="fix auth" />);
    expect(taskBox().value).toBe("fix auth");
    fireEvent.change(taskBox(), { target: { value: "fix auth now" } });
    unmount();

    await renderApp(<Open />);
    expect(taskBox().value).toBe("fix auth now");
  });
});
