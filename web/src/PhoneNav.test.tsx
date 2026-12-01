import { fireEvent, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { AnyRecord } from "./api";
import { fleet } from "./fleet";
import { PhoneNav } from "./PhoneNav";
import { factoryStatus, factoryStatuses, ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { renderApp } from "./test-utils";

const two = settings({
  machines: [
    { id: ME, name: "studio", address: "", key: "" },
    { id: OTHER, name: "laptop", address: "", key: "" },
  ],
});
const calm = [sample(ME, 1), sample(OTHER, 1)];
const asking: AnyRecord[] = [...calm, workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "waiting_for_you")];
const askingTwice: AnyRecord[] = [...calm, workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), terminal(ME, "t2", "w1"), session(ME, "s1", "w1", "t1", "waiting_for_you"), session(ME, "s2", "w1", "t2", "waiting_for_you")];

async function show(records: AnyRecord[], over: { stale?: boolean; online?: string[]; factory?: ReturnType<typeof factoryStatuses>; path?: string; sessions?: boolean } = {}) {
  const onSessions = vi.fn();
  const onPage = vi.fn();
  await renderApp(
    <PhoneNav machines={fleet(records, two, {}, over.online)} factory={over.factory} stale={over.stale} sessions={over.sessions ?? false} onSessions={onSessions} onPage={onPage} />,
    over.path,
  );
  return { onSessions, onPage, bar: () => within(screen.getByRole("navigation", { name: "Home" })) };
}

describe("PhoneNav", () => {
  it("is a bar below md with the three places as links and Sessions as a button", async () => {
    const { bar } = await show(calm);
    expect(screen.getByRole("navigation", { name: "Home" }).className.split(" ")).toContain("md:hidden");
    expect(bar().getAllByRole("link").map((l) => [l.textContent, l.getAttribute("href")])).toEqual([
      ["Board", "/"],
      ["Factory", "/factory"],
      ["Machines", "/machines"],
    ]);
    expect(bar().getByRole("button", { name: "Sessions" }).getAttribute("aria-controls")).toBeNull();
    expect(bar().queryByRole("button", { name: "Workspaces" })).toBeNull();
  });

  it("carries data-stale on the bar itself only while stale", async () => {
    await show(calm, { stale: true });
    const bar = screen.getByRole("navigation", { name: "Home" });
    expect(bar.hasAttribute("data-stale")).toBe(true);
    expect(bar.hasAttribute("data-fleet")).toBe(true);
  });

  it("carries no data-stale when not stale", async () => {
    await show(calm);
    expect(screen.getByRole("navigation", { name: "Home" }).hasAttribute("data-stale")).toBe(false);
  });

  it("opens the Sessions list from Sessions", async () => {
    const { bar, onSessions } = await show(calm);
    fireEvent.click(bar().getByRole("button", { name: "Sessions" }));
    expect(onSessions).toHaveBeenCalledOnce();
  });

  it("marks Sessions, and no place, as the current page while the list shows, whichever place the address is", async () => {
    const { bar } = await show(calm, { sessions: true, path: "/machines" });
    expect(bar().getByRole("button", { name: "Sessions" }).getAttribute("aria-current")).toBe("page");
    for (const name of ["Board", "Factory", "Machines"]) expect(bar().getByRole("link", { name }).getAttribute("aria-current")).toBeNull();
  });

  it.each(["/", "/factory", "/machines"])("draws no place lit or underlined while the Sessions page shows over %s", async (path) => {
    const { bar } = await show(calm, { sessions: true, path });
    for (const name of ["Board", "Factory", "Machines"]) {
      const link = bar().getByRole("link", { name });
      expect(link.className.split(" ").includes("text-neutral-50"), `${name} on ${path}`).toBe(false);
      expect(link.querySelector(".bg-neutral-100"), `${name} on ${path}`).toBeNull();
    }
  });

  it("draws Sessions lit and underlined while it is the page, and plain otherwise", async () => {
    const { bar } = await show(calm, { sessions: true });
    const tab = bar().getByRole("button", { name: "Sessions" });
    expect(tab.className.split(" ")).toContain("text-neutral-50");
    expect(tab.querySelector(".bg-neutral-100")).not.toBeNull();
  });

  it("tells the page a place was tapped, even the one the address already is", async () => {
    const { bar, onPage } = await show(calm, { sessions: true, path: "/" });
    for (const name of ["Board", "Factory", "Machines"]) fireEvent.click(bar().getByRole("link", { name }));
    expect(onPage).toHaveBeenCalledTimes(3);
  });

  it.each([
    ["/", "Board"],
    ["/shipping", "Board"],
    ["/timeline", "Board"],
    ["/factory", "Factory"],
    ["/machines", "Machines"],
  ])("on %s marks %s as the current tab", async (path, current) => {
    const { bar } = await show(calm, { path });
    for (const name of ["Board", "Factory", "Machines"]) expect(bar().getByRole("link", { name }).getAttribute("aria-current")).toBe(name === current ? "page" : null);
    expect(bar().getByRole("button", { name: "Sessions" }).getAttribute("aria-current")).toBeNull();
  });

  it.each([
    ["/", "Board"],
    ["/shipping", "Board"],
    ["/timeline", "Board"],
    ["/factory", "Factory"],
    ["/machines", "Machines"],
  ])("on %s draws %s alone as the current tab, lit and underlined", async (path, current) => {
    const { bar } = await show(calm, { path });
    for (const name of ["Board", "Factory", "Machines"]) {
      const link = bar().getByRole("link", { name });
      expect(link.className.split(" ").includes("text-neutral-50"), `${name} on ${path}`).toBe(name === current);
      expect(link.querySelector(".bg-neutral-100") !== null, `${name} on ${path}`).toBe(name === current);
    }
  });

  it("counts what needs you on Board, in amber, with words", async () => {
    const { bar } = await show(asking);
    const link = bar().getByRole("link", { name: "Board, 1 needs you" });
    expect(link.querySelector(".bg-amber-400")?.textContent).toBe("1");
  });

  it("counts terminals, not workspaces: two waiting in one workspace make 2", async () => {
    const { bar } = await show(askingTwice);
    const link = bar().getByRole("link", { name: "Board, 2 need you" });
    expect(link.querySelector(".bg-amber-400")?.textContent).toBe("2");
  });

  it("shows no count while nothing needs you", async () => {
    const { bar } = await show(calm);
    expect(bar().getByRole("link", { name: "Board" }).querySelector(".bg-amber-400")).toBeNull();
  });

  it("counts the held-up runs on Factory over every project, with words", async () => {
    const first = factoryStatus("p1", {}, { a: { kind: "stuck" }, b: { kind: "stuck" } });
    const { bar } = await show(calm, { factory: { ...first, ...factoryStatus("p2", {}, { c: { kind: "stuck" } }) } });
    const link = bar().getByRole("link", { name: "Factory, 3 held up" });
    expect(link.textContent).toContain("3");
  });

  it("shows no Factory count while no run is held up", async () => {
    const { bar } = await show(calm, { factory: { p1: { ...factoryStatuses().p1, held_up: [] } } });
    expect(bar().getByRole("link", { name: "Factory" })).toBeDefined();
  });

  it("marks Machines with a red dot, with words, while a machine is offline", async () => {
    const { bar } = await show(calm, { online: [ME] });
    expect(bar().getByRole("link", { name: "Machines, 1 offline" }).querySelector(".bg-red-400")).not.toBeNull();
  });

  it("shows no dot while every machine is online", async () => {
    const { bar } = await show(calm, { online: [ME, OTHER] });
    expect(bar().getByRole("link", { name: "Machines" }).querySelector(".bg-red-400")).toBeNull();
  });
});
