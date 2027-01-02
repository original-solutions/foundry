import { useRouterState } from "@tanstack/react-router";
import { fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useCommands } from "./commands";
import type { Needing } from "./needing";
import { emptyState, type MachineView } from "./fleet";
import { clearFlowFilter } from "./flow/filter";
import { ME, OTHER, settings } from "./test-fixtures";
import { renderApp, withFleet } from "./test-utils";
import { setTheme } from "./theme";

type Screen = Parameters<typeof useCommands>[0]["screen"];

function Palette({ screen: on }: { screen: Screen }) {
  const commands = useCommands({ screen: on, onNext: vi.fn(), onCreate: vi.fn(), onKeys: vi.fn() });
  const path = useRouterState({ select: (s) => s.location.pathname });
  return (
    <>
      <output aria-label="path">{path}</output>
      {commands.map((c) => (
        <button key={c.key} onClick={c.run}>
          {c.title}
          {c.hint ? ` (${c.hint})` : ""}
        </button>
      ))}
    </>
  );
}

afterEach(() => {
  localStorage.clear();
  delete document.documentElement.dataset.theme;
});

function Abouts({ next }: { next: Needing }) {
  const commands = useCommands({ screen: "board", next: { next, others: 0 }, onNext: vi.fn(), onCreate: vi.fn(), onKeys: vi.fn() });
  return <p>{commands.find((c) => c.key === "next")?.about}</p>;
}

describe("useCommands", () => {
  it("says a held-up factory run's whole reason in the next-that-needs-you command, not its cut label", async () => {
    const reason = "gate red: make check fails on main, see the gate log";
    const next: Needing = { terminal: "t1", workspace: "fac/1027-2", name: "opus", glyph: "done", label: "Stuck · gate red: make check…", fullLabel: `Stuck · ${reason}` };
    await renderApp(<Abouts next={next} />);
    expect(await screen.findByText(`fac/1027-2 / opus: Stuck · ${reason}.`)).toBeDefined();
  });

  it("offers no Sessions command on any screen, and no Factory, Shipping or Timeline view", async () => {
    for (const on of ["terminal", "board", "machines", "director", "settings"] as const) {
      const { unmount } = await renderApp(<Palette screen={on} />);
      const titles = (await screen.findAllByRole("button")).map((b) => b.textContent);
      for (const gone of ["Sessions", "Factory", "Shipping", "Timeline", "Board"]) expect(titles.some((t) => t === gone || t?.startsWith(`${gone} (`))).toBe(false);
      unmount();
    }
  });

  it("describes Flow as the five columns", async () => {
    function About() {
      const commands = useCommands({ screen: "terminal", onNext: vi.fn(), onCreate: vi.fn(), onKeys: vi.fn() });
      return <p>{commands.find((c) => c.title === "Flow")?.about}</p>;
    }
    await renderApp(<About />);
    expect(await screen.findByText("Every issue and workspace in five columns, from what needs you to what waits for merge.")).toBeDefined();
  });

  it("offers the open terminal's workspace's changes, so typing \"changes\" finds them", async () => {
    const open = vi.fn();
    function Changes() {
      const commands = useCommands({ screen: "terminal", onNext: vi.fn(), onCreate: vi.fn(), onKeys: vi.fn(), changes: { workspace: "fix login", open } });
      const found = commands.find((c) => c.key === "changes");
      return <button onClick={found?.run}>{found ? `${found.title} | ${found.group}` : "none"}</button>;
    }
    await renderApp(<Changes />);
    const button = await screen.findByRole("button", { name: "Changes in fix login | Do" });
    button.click();
    expect(open).toHaveBeenCalled();
  });

  it.each([
    ["Flow", "/"],
    ["Machines", "/machines"],
    ["Director", "/director"],
    ["Settings", "/settings"],
  ])("goes to %s at %s", async (title, to) => {
    await renderApp(<Palette screen="terminal" />, "/terminals/x");
    fireEvent.click(await screen.findByRole("button", { name: title }));
    expect((await screen.findByLabelText("path")).textContent).toBe(to);
  });

  it("offers the views in the order of the top bar, with Director after Machines", async () => {
    await renderApp(<Palette screen="terminal" />);
    const titles = (await screen.findAllByRole("button")).map((b) => b.textContent);
    expect(titles.slice(0, 4)).toEqual(["Flow", "Machines", "Director", "Settings"]);
  });

  it.each([
    ["board", "Flow"],
    ["machines", "Machines"],
    ["director", "Director"],
    ["settings", "Settings"],
  ] as const)("says Here on %s alone when that is the screen", async (on, title) => {
    await renderApp(<Palette screen={on} />);
    const hinted = (await screen.findAllByRole("button")).filter((b) => b.textContent?.endsWith("(Here)")).map((b) => b.textContent);
    expect(hinted).toEqual([`${title} (Here)`]);
  });

  it("says Here nowhere on a terminal", async () => {
    await renderApp(<Palette screen="terminal" />);
    expect((await screen.findAllByRole("button")).filter((b) => b.textContent?.includes("(Here)"))).toEqual([]);
  });

  it("offers to switch to the light theme while dark, and flips it, then offers the dark one", async () => {
    setTheme("dark");
    await renderApp(<Palette screen="board" />);
    fireEvent.click(await screen.findByRole("button", { name: "Switch to light theme" }));
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(localStorage.getItem("foundry.theme")).toBe("light");
    expect(screen.queryByRole("button", { name: "Switch to light theme" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Switch to dark theme" }));
    expect(document.documentElement.dataset.theme).toBe("dark");
  });
});

describe("flow filter commands", () => {
  const KEY = "foundry.flow.filter";
  const machine = (id: string, name: string): MachineView => ({ id, name, listed: true, status: "online", sample: null, workspaces: [] });
  const shared = settings({
    projects: [
      { id: "p2", name: "two", repo: "https://github.com/o/s" },
      { id: "p1", name: "demo", repo: "https://github.com/o/r" },
    ],
  });
  const state = { ...emptyState, synced: true, settings: shared };
  const palette = (on: "terminal" | "board" = "terminal") => renderApp(withFleet(<Palette screen={on} />, { state, sent: state, machines: [machine(OTHER, "foundry-mini"), machine(ME, "studio")] }), "/machines");
  const stored = () => JSON.parse(localStorage.getItem(KEY) ?? "null") as unknown;
  const titles = () => screen.getAllByRole("button").map((b) => b.textContent);

  beforeEach(() => clearFlowFilter());

  it("offers one Filter Flow command per project in Settings order, then per machine in the strip's order, after New task", async () => {
    await palette();
    await screen.findByRole("button", { name: "New task" });
    const all = titles();
    const filters = all.filter((t) => t?.startsWith("Filter Flow: "));
    expect(filters).toEqual(["Filter Flow: two", "Filter Flow: demo", "Filter Flow: foundry-mini", "Filter Flow: studio"]);
    expect(all.indexOf("Filter Flow: two")).toBeGreaterThan(all.indexOf("New task"));
    expect(all.indexOf("Filter Flow: studio")).toBeLessThan(all.findIndex((t) => t?.startsWith("Settings: ")));
    expect(all).not.toContain("Clear Flow filter");
  });

  it("puts every Filter Flow command in group Do", async () => {
    function Groups() {
      const commands = useCommands({ screen: "terminal", onNext: vi.fn(), onCreate: vi.fn(), onKeys: vi.fn() });
      return <p>{commands.filter((c) => c.title.startsWith("Filter Flow") || c.title === "Clear Flow filter").map((c) => c.group).join(",")}</p>;
    }
    localStorage.setItem(KEY, JSON.stringify({ project: "p1" }));
    await renderApp(withFleet(<Groups />, { state, sent: state, machines: [machine(ME, "studio")] }));
    expect(await screen.findByText("Do,Do,Do,Do")).toBeDefined();
  });

  it("names the Filter Flow commands and the Settings pages as two families, so the palette can fold each into one row, and leaves Clear Flow filter alone", async () => {
    function Families() {
      const commands = useCommands({ screen: "board", onNext: vi.fn(), onCreate: vi.fn(), onKeys: vi.fn() });
      return <p>{commands.map((c) => `${c.title}=${c.family ?? ""}`).join("|")}</p>;
    }
    localStorage.setItem(KEY, JSON.stringify({ project: "p1" }));
    await renderApp(withFleet(<Families />, { state, sent: state, machines: [machine(ME, "studio")] }));
    const text = (await screen.findByText(/Filter Flow: studio/)).textContent ?? "";
    expect(text).toContain("Filter Flow: studio=Filter Flow:");
    expect(text).toContain("Settings: Factory=Settings:");
    expect(text).toContain("Clear Flow filter=|");
    expect(text).toContain("New task=|");
  });

  it("sets the project half and goes to Flow, says On for it, and turns it off when run again", async () => {
    await palette();
    fireEvent.click(await screen.findByRole("button", { name: "Filter Flow: demo" }));
    expect(stored()).toEqual({ project: "p1" });
    expect(await screen.findByText("/", { selector: "output" })).toBeDefined();
    expect(screen.getByRole("button", { name: "Filter Flow: demo (On)" })).toBeDefined();
    expect(screen.getByRole("button", { name: "Filter Flow: two" })).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Filter Flow: two" }));
    expect(stored()).toEqual({ project: "p2" });
    fireEvent.click(screen.getByRole("button", { name: "Filter Flow: two (On)" }));
    expect(stored()).toBeNull();
  });

  it("sets the machine half and keeps the project half, and Clear Flow filter turns both off", async () => {
    localStorage.setItem(KEY, JSON.stringify({ project: "p1" }));
    await palette();
    fireEvent.click(await screen.findByRole("button", { name: "Filter Flow: foundry-mini" }));
    expect(stored()).toEqual({ project: "p1", machine: OTHER });
    expect(await screen.findByText("/", { selector: "output" })).toBeDefined();
    expect(screen.getByRole("button", { name: "Filter Flow: foundry-mini (On)" })).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Clear Flow filter" }));
    expect(stored()).toBeNull();
    expect(screen.queryByRole("button", { name: "Clear Flow filter" })).toBeNull();
    expect(titles().filter((t) => t?.endsWith("(On)"))).toEqual([]);
  });

  it("offers no Filter Flow command without a fleet", async () => {
    await renderApp(<Palette screen="terminal" />);
    await screen.findByRole("button", { name: "New task" });
    expect(titles().filter((t) => t?.startsWith("Filter Flow"))).toEqual([]);
  });
});

describe("the Settings pages in Jump to", () => {
  const pages = () => screen.getAllByRole("button", { name: /^Settings: / });

  it("lists every page in the order of the menu", async () => {
    await renderApp(<Palette screen="board" />);
    expect(pages().map((b) => b.textContent!.replace("Settings: ", ""))).toEqual(["Factory", "Projects", "Schedules", "Machines", "AI accounts", "Skills", "Director", "Council", "Review Gate", "Council Review Gate", "Credentials", "Vims", "This browser", "When nobody is watching", "Labs"]);
  });

  it.each([
    ["Credentials", "/settings/credentials"],
    ["Director", "/settings/director"],
    ["Council", "/settings/council"],
    ["Review Gate", "/settings/review-gate"],
    ["Council Review Gate", "/settings/council-gate"],
    ["Vims", "/settings/integrations/vims"],
    ["This browser", "/settings/browser"],
    ["Labs", "/settings/labs"],
    ["When nobody is watching", "/settings/watching"],
  ])("opens %s at its own address", async (label, path) => {
    await renderApp(<Palette screen="board" />);
    fireEvent.click(screen.getByRole("button", { name: `Settings: ${label}` }));
    await vi.waitFor(() => expect(screen.getByLabelText("path").textContent).toBe(path));
  });
});
