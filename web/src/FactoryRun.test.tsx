import { screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Issue, RunWorkspace, WorkspaceLink } from "./FactoryRun";
import { fleet } from "./fleet";
import { liveRun, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { renderApp } from "./test-utils";

const machines = () =>
  fleet(
    [
      sample(ME, 1),
      workspace(ME, "w0", "fac/12-0"),
      workspace(ME, "w1", "fac/12-1"),
      terminal(ME, "t1", "w1"),
      terminal(ME, "t2", "w1"),
      session(ME, "s1", "w1", "t1", "idle"),
      session(ME, "s2", "w1", "t2", "idle"),
    ],
    settings(),
  );

describe("RunWorkspace on a host", () => {
  const host = (extra: { waits_on?: string; unreachable?: boolean }) =>
    liveRun({ host: { kind: "vims", workspace: "vims-ws-12", unreachable: false, ...extra } });

  it("says what the run waits on", async () => {
    await renderApp(<RunWorkspace run={host({ waits_on: "the gate" })} machines={[]} />);
    expect(screen.getByText("vims-ws-12")).toBeTruthy();
    expect(screen.getByText("waits on the gate")).toBeTruthy();
    expect(screen.queryByText("Vims cannot be reached")).toBeNull();
  });

  it("says when the host cannot be reached", async () => {
    await renderApp(<RunWorkspace run={host({ unreachable: true })} machines={[]} />);
    expect(screen.getByText("Vims cannot be reached")).toBeTruthy();
    expect(screen.queryByText(/waits on/)).toBeNull();
  });
});

describe("RunWorkspace on a machine", () => {
  it("links the terminal of the run's session, not the workspace's first row", async () => {
    await renderApp(<RunWorkspace run={liveRun({ workspaces: ["w1"], sessions: ["s2"] })} machines={machines()} />);
    expect(screen.getByRole("link", { name: "fac/12-1" }).getAttribute("href")).toBe("/terminals/t2");
  });

  it("says the workspace is not here yet when no machine holds it", async () => {
    await renderApp(<RunWorkspace run={liveRun({ workspaces: ["w9"] })} machines={machines()} />);
    expect(screen.getByText("workspace not here yet")).toBeTruthy();
    expect(screen.queryByRole("link")).toBeNull();
  });
});

describe("WorkspaceLink", () => {
  it("picks the newest listed workspace a machine holds", async () => {
    await renderApp(<WorkspaceLink workspaces={["w0", "w1", "w9"]} machines={machines()} missing="gone" />);
    expect(screen.getByRole("link", { name: "fac/12-1" }).getAttribute("href")).toBe("/terminals/t1");
  });

  it("falls back to the workspace's first row when no listed session is in it", async () => {
    await renderApp(<WorkspaceLink workspaces={["w1"]} sessions={["s9"]} machines={machines()} missing="gone" />);
    expect(screen.getByRole("link", { name: "fac/12-1" }).getAttribute("href")).toBe("/terminals/t1");
  });

  it("shows the name without a link when the workspace has no terminal", async () => {
    await renderApp(<WorkspaceLink workspaces={["w1", "w0"]} machines={machines()} missing="gone" />);
    expect(screen.getByText("fac/12-0")).toBeTruthy();
    expect(screen.queryByRole("link")).toBeNull();
  });

  it("labels the link with the workspace name when it shows other content", async () => {
    await renderApp(
      <WorkspaceLink workspaces={["w1"]} sessions={["s2"]} machines={machines()} missing="gone">
        open
      </WorkspaceLink>,
    );
    const link = screen.getByRole("link", { name: "fac/12-1" });
    expect(link.textContent).toBe("open");
    expect(link.getAttribute("href")).toBe("/terminals/t2");
  });
});

describe("Issue", () => {
  const repo = { owner: "acme", repo: "widgets" };

  it("links a GitHub issue", async () => {
    await renderApp(<Issue number={123} repo={repo} />);
    expect(screen.getByRole("link", { name: "#123" }).getAttribute("href")).toBe("https://github.com/acme/widgets/issues/123");
  });

  it("shows a prefixed key as it is written, with no link", async () => {
    await renderApp(<Issue number="ISS-123" repo={repo} />);
    expect(screen.getByText("ISS-123").tagName).toBe("SPAN");
    expect(screen.queryByRole("link")).toBeNull();
  });
});
