import { fireEvent, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { fleet, withFactory } from "./fleet";
import { TabStrip } from "./TabStrip";
import { factoryStatus, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { renderApp } from "./test-utils";

describe("TabStrip", () => {
  it("lets each tab give up width before the strip scrolls, so a lone tab fits a phone and a crowded strip cuts names with an ellipsis, not mid-tab", async () => {
    const [machine] = fleet([sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle"), terminal(ME, "t2", "w1")], settings());
    await renderApp(<TabStrip workspace={machine.workspaces[0]} machine={machine} active="t1" changed={new Set()} />);
    for (const tab of screen.getAllByRole("tab")) {
      expect(tab.classList.contains("shrink-0")).toBe(false);
      expect(tab.classList.contains("shrink")).toBe(true);
      expect(tab.classList.contains("min-w-24")).toBe(true);
    }
  });

  it("lets a lone tab shrink to the room beside the workspace name, cutting its label with an ellipsis rather than running under the +", async () => {
    const [machine] = fleet([sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle")], settings());
    await renderApp(<TabStrip workspace={machine.workspaces[0]} machine={machine} active="t1" changed={new Set()} />);
    const tab = screen.getByRole("tab");
    for (const look of ["shrink", "min-w-0", "overflow-hidden"]) expect(tab.classList.contains(look)).toBe(true);
    expect(screen.getByRole("tablist").classList.contains("max-md:grow-[2]")).toBe(true);
    expect(within(tab).getByText(/opus/).closest(".max-md\\:hidden")).not.toBeNull();
    const label = within(tab).getByText("Ready");
    expect(label.classList.contains("truncate")).toBe(true);
    expect(label.classList.contains("shrink-0")).toBe(true);
    expect(label.classList.contains("max-w-[calc(100%-1.3125rem)]")).toBe(true);
  });
});

describe("TabStrip on a phone", () => {
  it("keeps a lone tab's status whole below 768 px, so the workspace name beside the strip gives up the room instead", async () => {
    const [machine] = fleet([sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle")], settings());
    await renderApp(<TabStrip workspace={machine.workspaces[0]} machine={machine} active="t1" changed={new Set()} />);
    expect(screen.getByRole("tablist").classList.contains("max-md:min-w-fit")).toBe(true);
  });
});

describe("TabStrip crowded", () => {
  it("cuts the open tab's status before its name when tabs share the strip, so the open tab still says which it is", async () => {
    const [machine] = fleet([sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle"), terminal(ME, "t2", "w1")], settings());
    await renderApp(<TabStrip workspace={machine.workspaces[0]} machine={machine} active="t1" changed={new Set()} />);
    const tab = screen.getByRole("tab", { selected: true });
    const label = within(tab).getByText("Ready");
    const name = within(tab).getByText(/opus/).closest("span.flex")!;
    expect(label.classList.contains("shrink-0")).toBe(false);
    expect(label.classList.contains("truncate")).toBe(true);
    expect(name.classList.contains("shrink-[8]")).toBe(false);
  });
});

describe("TabStrip and the factory", () => {
  it("says a held-up run's stage on its ended terminals' tabs, with the whole reason in the tooltip", async () => {
    const reason = "gate red: make check fails on main, see the gate log";
    const [machine] = withFactory(
      fleet([sample(ME, 1), workspace(ME, "w1", "fac/1027-2"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "finished"), terminal(ME, "t2", "w1", "exited", { exit_code: 0 })], settings()),
      factoryStatus("p1", {}, { "o__r__1027__2": { kind: "stuck", workspaces: ["w1"], reason } }),
    );
    await renderApp(<TabStrip workspace={machine.workspaces[0]} machine={machine} active="t1" changed={new Set(["t2"])} />);
    const open = screen.getByRole("tab", { name: /^opus/ });
    expect(open.getAttribute("title")).toBe(`fac/1027-2 / opus: Stuck · ${reason}`);
    expect(screen.getByRole("tab", { name: /^shell/ }).getAttribute("title")).toBe(`fac/1027-2 / shell: Stuck · ${reason}`);
    expect(screen.getAllByText("Stuck · gate red: make check…")).toHaveLength(2);
    expect(screen.queryByText("Ended")).toBeNull();
  });

  it("tells a screen reader that the open tab's shell failed, though its label says the run's stage", async () => {
    const [machine] = withFactory(
      fleet([sample(ME, 1), workspace(ME, "w1", "fac/214-1"), terminal(ME, "t1", "w1", "exited", { exit_code: 2 })], settings()),
      factoryStatus("p1", { o__r__214__1: ["w1"] }),
    );
    await renderApp(<TabStrip workspace={machine.workspaces[0]} machine={machine} active="t1" changed={new Set()} />);
    const tab = screen.getByRole("tab", { name: /^shell.*Failed · exit 2 — Building$/ });
    expect(within(tab).getByText("Building").getAttribute("title")).toBe("Failed · exit 2 — Building");
  });
});

describe("TabStrip keys", () => {
  it("is one Tab stop on the open tab, and the arrow keys, Home and End move the keyboard along the tabs, round at the ends", async () => {
    const [machine] = fleet(
      [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle"), terminal(ME, "t2", "w1"), terminal(ME, "t3", "w1")],
      settings(),
    );
    await renderApp(<TabStrip workspace={machine.workspaces[0]} machine={machine} active="t2" changed={new Set()} />);
    const tabs = screen.getAllByRole("tab");
    expect(tabs.map((t) => t.getAttribute("tabindex"))).toEqual(["-1", "0", "-1"]);
    tabs[1].focus();
    fireEvent.keyDown(tabs[1], { key: "ArrowRight" });
    expect(document.activeElement).toBe(tabs[2]);
    fireEvent.keyDown(tabs[2], { key: "ArrowRight" });
    expect(document.activeElement).toBe(tabs[0]);
    fireEvent.keyDown(tabs[0], { key: "ArrowLeft" });
    expect(document.activeElement).toBe(tabs[2]);
    fireEvent.keyDown(tabs[2], { key: "Home" });
    expect(document.activeElement).toBe(tabs[0]);
    fireEvent.keyDown(tabs[0], { key: "End" });
    expect(document.activeElement).toBe(tabs[2]);
  });
});
