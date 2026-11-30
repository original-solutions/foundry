import { fireEvent, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { AnyRecord, MachineSample } from "./api";
import { fleet } from "./fleet";
import { viewLook } from "./Modal";
import { factoryStatus, factoryStatuses, ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { renderApp } from "./test-utils";
import { TopBar } from "./TopBar";
import type { FleetAlertsSummary } from "./attention/AttentionList";

const two = settings({
  machines: [
    { id: ME, name: "studio", address: "", key: "" },
    { id: OTHER, name: "laptop", address: "", key: "" },
  ],
});

/** A sample of `owner` with the update fields given. */
function at(owner: string, update: Partial<Pick<MachineSample, "version" | "update_ready">>): AnyRecord {
  const r = sample(owner, 1) as AnyRecord & { kind: "machine_sample" };
  return { ...r, body: { ...r.body, ...update } };
}

const calm = [sample(ME, 1), sample(OTHER, 1)];
const asking: AnyRecord[] = [...calm, workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "waiting_for_you")];
const askingTwice: AnyRecord[] = [...calm, workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), terminal(ME, "t2", "w1"), session(ME, "s1", "w1", "t1", "waiting_for_you"), session(ME, "s2", "w1", "t2", "waiting_for_you")];

async function show(records: AnyRecord[], over: { online?: string[]; factory?: ReturnType<typeof factoryStatuses>; path?: string; alerts?: FleetAlertsSummary; sessionsOpen?: boolean } = {}) {
  const onJump = vi.fn();
  const onSessions = vi.fn();
  const onCreate = vi.fn();
  const machines = fleet(records, two, {}, over.online);
  await renderApp(<TopBar machines={machines} factory={over.factory} alerts={over.alerts ?? { count: 0, failed: false, present: false }} sessionsOpen={over.sessionsOpen ?? false} onSessions={onSessions} onJump={onJump} onCreate={onCreate} />, over.path);
  return { onJump, onCreate, onSessions };
}

describe("TopBar", () => {
  it("names the app, links to the three places and to Settings, and has Jump to and New task", async () => {
    await show(calm);
    expect(screen.getByRole("link", { name: "Foundry" }).getAttribute("href")).toBe("/");
    expect(screen.getByRole("link", { name: "Board" }).getAttribute("href")).toBe("/");
    expect(screen.getByRole("link", { name: "Factory" }).getAttribute("href")).toBe("/factory");
    expect(screen.getByRole("link", { name: "Machines" }).getAttribute("href")).toBe("/machines");
    expect(screen.getByRole("link", { name: "Settings" }).getAttribute("href")).toBe("/settings");
  });

  it("opens the palette from Jump to and the New task dialog from New task", async () => {
    const { onJump, onCreate } = await show(calm);
    fireEvent.click(screen.getByRole("button", { name: "Jump to" }));
    expect(onJump).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "New task" }));
    expect(onCreate).toHaveBeenCalledTimes(1);
  });

  it("has a Sessions button showing the key, which toggles the list, and says whether it shows", async () => {
    const { onSessions } = await show(calm);
    const button = screen.getByRole("button", { name: "Sessions" });
    expect(button.getAttribute("aria-expanded")).toBe("false");
    expect(button.querySelector("kbd")!.textContent).toMatch(/^(⌘B|Ctrl B)$/);
    expect(button.querySelector("kbd")!.getAttribute("aria-hidden")).toBe("true");
    fireEvent.click(button);
    expect(onSessions).toHaveBeenCalledTimes(1);
  });

  it("marks the Sessions button expanded while the list shows", async () => {
    await show(calm, { sessionsOpen: true });
    expect(screen.getByRole("button", { name: "Sessions" }).getAttribute("aria-expanded")).toBe("true");
  });

  it("hides the Sessions button below md, where the bottom bar's Sessions tab is", async () => {
    await show(calm);
    expect(screen.getByRole("button", { name: "Sessions" }).className.split(" ")).toEqual(expect.arrayContaining(["hidden", "md:flex"]));
  });

  it("hides the destinations below md and keeps the mark, Jump to, New task and Settings", async () => {
    await show(calm);
    for (const name of ["Board", "Factory", "Machines"]) expect(screen.getByRole("link", { name }).className.split(" ")).toEqual(expect.arrayContaining(["hidden", "md:flex"]));
    for (const element of [screen.getByRole("link", { name: "Foundry" }), screen.getByRole("button", { name: "Jump to" }), screen.getByRole("button", { name: "New task" }), screen.getByRole("link", { name: "Settings" })]) {
      expect(element.className.split(" ")).not.toContain("hidden");
    }
  });

  it("shows the word Foundry from md only, the link keeping its name below it", async () => {
    await show(calm);
    const link = screen.getByRole("link", { name: "Foundry" });
    expect(link.querySelector("span")!.className.split(" ")).toEqual(expect.arrayContaining(["hidden", "md:inline"]));
    expect(link.getAttribute("aria-label")).toBe("Foundry");
  });

  describe("aria-current", () => {
    it.each([
      ["/", "Board"],
      ["/shipping", "Board"],
      ["/timeline", "Board"],
      ["/factory", "Factory"],
      ["/machines", "Machines"],
    ])("on %s marks %s alone", async (path, current) => {
      await show(calm, { path });
      for (const name of ["Board", "Factory", "Machines"]) {
        const link = screen.getByRole("link", { name });
        expect(link.getAttribute("aria-current"), `${name} on ${path}`).toBe(name === current ? "page" : null);
      }
    });

    it.each([
      ["/", "Board"],
      ["/shipping", "Board"],
      ["/timeline", "Board"],
      ["/factory", "Factory"],
      ["/machines", "Machines"],
    ])("on %s draws %s alone in the current look", async (path, current) => {
      await show(calm, { path });
      for (const name of ["Board", "Factory", "Machines"]) {
        const classes = screen.getByRole("link", { name }).className.split(" ");
        expect(classes, `${name} on ${path}`).toEqual(expect.arrayContaining((name === current ? viewLook.on : viewLook.off).split(" ")));
        expect(classes, `${name} on ${path}`).not.toEqual(expect.arrayContaining((name === current ? viewLook.off : viewLook.on).split(" ")));
      }
    });

    it("marks none of the three on Settings", async () => {
      await show(calm, { path: "/settings" });
      for (const name of ["Board", "Factory", "Machines"]) expect(screen.getByRole("link", { name }).getAttribute("aria-current")).toBeNull();
    });
  });

  describe("the Board count", () => {
    it("shows how many terminals need you, in amber, with words", async () => {
      await show(asking);
      const link = screen.getByRole("link", { name: "Board, 1 needs you" });
      expect(link.textContent).toContain("1");
      expect(link.querySelector(".bg-amber-400")).not.toBeNull();
    });

    it("counts terminals, not workspaces: two waiting in one workspace make 2", async () => {
      await show(askingTwice);
      const link = screen.getByRole("link", { name: "Board, 2 need you" });
      expect(link.querySelector(".bg-amber-400")?.textContent).toBe("2");
    });

    it("is absent while none needs you", async () => {
      await show(calm);
      expect(screen.getByRole("link", { name: "Board" }).querySelector(".bg-amber-400")).toBeNull();
      expect(screen.queryByText(/need.* you/)).toBeNull();
    });
  });

  describe("the fleet alerts dot", () => {
    it("is a grey dot on the Board link while fleet alerts are present, with words, besides the amber count", async () => {
      await show(asking, { alerts: { count: 3, failed: false, present: true } });
      const link = screen.getByRole("link", { name: "Board, 1 needs you, 3 fleet alerts" });
      expect(link.querySelector(".bg-amber-400")).not.toBeNull();
      const dot = link.querySelector(".bg-neutral-400")!;
      expect(dot.getAttribute("aria-hidden")).toBe("true");
      expect(dot.className).toMatch(/size-1\.5/);
    });

    it("says one fleet alert in the singular, and shows the dot with no count when nothing needs you", async () => {
      await show(calm, { alerts: { count: 1, failed: false, present: true } });
      const link = screen.getByRole("link", { name: "Board, 1 fleet alert" });
      expect(link.querySelector(".bg-neutral-400")).not.toBeNull();
      expect(link.querySelector(".bg-amber-400")).toBeNull();
    });

    it("is absent while there are none, and on no other link", async () => {
      await show(calm, { alerts: { count: 0, failed: false, present: false } });
      expect(screen.getByRole("link", { name: "Board" }).querySelector(".bg-neutral-400")).toBeNull();
      expect(screen.queryByText(/fleet alert/)).toBeNull();
    });

    it("says the alerts could not be read, with the dot, when the read failed", async () => {
      await show(calm, { alerts: { count: 0, failed: true, present: true } });
      const link = screen.getByRole("link", { name: "Board, fleet alerts could not be read" });
      expect(link.querySelector(".bg-neutral-400")).not.toBeNull();
    });

    it("stays off the Factory and Machines links", async () => {
      await show(calm, { alerts: { count: 2, failed: false, present: true } });
      expect(screen.getByRole("link", { name: "Factory" }).querySelector(".bg-neutral-400")).toBeNull();
      expect(screen.getByRole("link", { name: "Machines" }).querySelector(".bg-neutral-400")).toBeNull();
    });
  });

  describe("the Factory count", () => {
    const records = [...calm, workspace(ME, "w1", "a"), workspace(ME, "w2", "b")];

    it("sums the held-up runs over the projects, muted", async () => {
      const first = factoryStatus("p1", {}, { a: { kind: "stuck" }, b: { kind: "stuck" } });
      await show(records, { factory: { ...first, ...factoryStatus("p2", {}, { c: { kind: "stuck" } }) } });
      const link = screen.getByRole("link", { name: "Factory, 3 held up" });
      expect(link.textContent).toContain("3");
      expect(link.querySelector(".bg-amber-400")).toBeNull();
    });

    it("is absent while no run is held up, or no status has arrived", async () => {
      await show(records, { factory: { p1: { ...factoryStatuses().p1, held_up: [] } } });
      expect(screen.getByRole("link", { name: "Factory" })).toBeDefined();
      expect(screen.queryByText(/held up/)).toBeNull();
    });

    it("is absent with no statuses at all", async () => {
      await show(records);
      expect(screen.getByRole("link", { name: "Factory" })).toBeDefined();
    });
  });

  describe("the Machines dot", () => {
    it("is red while a machine is offline, with words", async () => {
      await show(calm, { online: [ME] });
      const link = screen.getByRole("link", { name: "Machines, 1 offline" });
      expect(link.querySelector(".bg-red-400")).not.toBeNull();
    });

    it("is absent while every machine is online", async () => {
      await show(calm, { online: [ME, OTHER] });
      expect(screen.getByRole("link", { name: "Machines" }).querySelector(".bg-red-400")).toBeNull();
    });
  });

  describe("the release dot", () => {
    it("leaves out a machine that is not listed", async () => {
      await show([at(ME, { version: "0.9.0" }), at("machine-4", { version: "0.9.0", update_ready: "v0.9.1" })]);
      const link = screen.getByRole("link", { name: "Settings" });
      expect(link.getAttribute("href")).toBe("/settings");
      expect(link.querySelector(".bg-sky-300")).toBeNull();
    });

    it("is absent, and Settings links to /settings, while no listed machine has a release waiting", async () => {
      await show([at(ME, { version: "0.9.0" }), at(OTHER, { version: "0.9.0" })]);
      const link = screen.getByRole("link", { name: "Settings" });
      expect(link.getAttribute("href")).toBe("/settings");
      expect(link.querySelector(".bg-sky-300")).toBeNull();
    });

    it("shows a sky dot, labels the link and sends it to Settings → Machines while one is waiting", async () => {
      await show([at(ME, { version: "0.8.0", update_ready: "v0.9.0" }), at(OTHER, { version: "0.9.0" })]);
      const link = screen.getByRole("link", { name: "Settings, release waiting" });
      expect(link.getAttribute("href")).toBe("/settings/machines");
      expect(link.querySelector(".bg-sky-300")).not.toBeNull();
      expect(screen.queryByRole("link", { name: "Settings" })).toBeNull();
    });
  });
});
