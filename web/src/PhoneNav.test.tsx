import { cleanup, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { AnyRecord, MachineHeld } from "./api";
import { emptyState, fleet } from "./fleet";
import { needsMark, useFlowNeeds } from "./flow/FlowTopBar";
import { useFlowBoard } from "./flow/useFlowBoard";
import { PhoneNav } from "./PhoneNav";
import { ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, renderApp, withFleet } from "./test-utils";

const two = settings({
  machines: [
    { id: ME, name: "studio", address: "", key: "" },
    { id: OTHER, name: "laptop", address: "", key: "" },
  ],
});
const calm = [sample(ME, 1), sample(OTHER, 1)];
const asking: AnyRecord[] = [...calm, workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "waiting_for_you")];
const names = ["Flow", "Machines", "Settings"];

function Nav() {
  return <PhoneNav needs={useFlowNeeds(useFlowBoard())} />;
}

async function show(records: AnyRecord[], over: { held?: Record<string, MachineHeld>; stale?: boolean; online?: string[]; path?: string; attention?: () => Response } = {}) {
  fakeDaemon({ "/api/attention": over.attention ?? (() => json(200, { items: [] })) });
  await renderApp(withFleet(<Nav />, { machines: fleet(records, two, {}, over.online), stale: over.stale ?? false, state: { ...emptyState, synced: true, held: over.held ?? {} } }), over.path);
  return { bar: () => within(screen.getByRole("navigation", { name: "Home" })) };
}

const tab = (bar: ReturnType<typeof within>, name: string) => bar.getByRole("link", { name: new RegExp(`^${name}`) });

describe("PhoneNav", () => {
  it("is a bar below md with Flow, Machines and Settings as links, and no Sessions button", async () => {
    const { bar } = await show(calm, { online: [ME, OTHER] });
    const nav = screen.getByRole("navigation", { name: "Home" });
    expect(nav.className.split(" ")).toContain("md:hidden");
    expect(nav.className.split(" ")).toContain("grid-cols-3");
    expect(bar().getAllByRole("link").map((l) => [l.textContent, l.getAttribute("href")])).toEqual([
      ["Flow", "/"],
      ["Machines", "/machines"],
      ["Settings", "/settings"],
    ]);
    expect(bar().queryByRole("button")).toBeNull();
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

  it.each([
    ["/", "Flow"],
    ["/factory", "Flow"],
    ["/settingsx", "Flow"],
    ["/terminals/t1", null],
    ["/machines", "Machines"],
    ["/settings", "Settings"],
    ["/settings/factory", "Settings"],
  ])("on %s marks %s as the current tab, lit and underlined", async (path, current) => {
    const { bar } = await show(calm, { path, online: [ME, OTHER] });
    for (const name of names) {
      const link = tab(bar(), name);
      expect(link.getAttribute("aria-current"), `${name} on ${path}`).toBe(name === current ? "page" : null);
      expect(link.className.split(" ").includes("text-neutral-50"), `${name} on ${path}`).toBe(name === current);
      expect(link.querySelector(".bg-neutral-100") !== null, `${name} on ${path}`).toBe(name === current);
    }
  });

  it("counts what needs you on Flow, in amber, with words", async () => {
    const { bar } = await show(asking, { path: "/machines" });
    const link = await waitFor(() => bar().getByRole("link", { name: "Flow, 1 needs you" }));
    expect(link.querySelector(".bg-amber-400")?.textContent).toBe("1");
  });

  it("marks Flow with ! and words when the attention read failed", async () => {
    const { bar } = await show(asking, { path: "/machines", attention: () => json(500, { error: "down" }) });
    const link = await waitFor(() => bar().getByRole("link", { name: "Flow, could not read what needs you" }));
    expect(link.querySelector(".bg-amber-400")?.textContent).toBe("!");
  });

  it("shows the needs it is handed in the top bar's needs mark, not a count of its own", async () => {
    fakeDaemon({ "/api/attention": () => json(200, { items: [] }) });
    await renderApp(withFleet(<PhoneNav needs={{ count: 4, unread: false, words: "4 need you" }} />, { machines: fleet(calm, two, {}), stale: false }), "/machines");
    const link = within(screen.getByRole("navigation", { name: "Home" })).getByRole("link", { name: "Flow, 4 need you" });
    const badge = link.querySelector("[aria-hidden='true'].rounded-full") as HTMLElement;
    expect(badge.textContent).toBe("4");
    expect(badge.className.split(/\s+/)).toEqual(expect.arrayContaining(needsMark.split(" ")));
  });

  it("shows no count on Flow while nothing needs you", async () => {
    const { bar } = await show(calm);
    await waitFor(() => expect(bar().getByRole("link", { name: "Flow" })).toBeDefined());
    expect(bar().getByRole("link", { name: "Flow" }).querySelector(".bg-amber-400")).toBeNull();
  });

  it("marks Machines with a red dot, with words, while a machine is offline", async () => {
    const { bar } = await show(calm, { online: [ME] });
    expect(bar().getByRole("link", { name: "Machines, 1 offline" }).querySelector(".bg-red-400")).not.toBeNull();
  });

  it("marks Settings with a dot and words, and opens the machines' settings, while a release waits", async () => {
    const waiting = sample(ME, 2) as AnyRecord & { kind: "machine_sample" };
    const { bar } = await show([{ ...waiting, body: { ...waiting.body, version: "0.9.0", update_ready: "v0.9.1" } }, sample(OTHER, 1)], { online: [ME, OTHER] });
    const link = bar().getByRole("link", { name: "Settings, release waiting" });
    expect(link.getAttribute("href")).toBe("/settings/machines");
    expect(link.querySelector("[aria-hidden='true'].rounded-full")).not.toBeNull();
  });

  it("marks Settings while only an agent CLI update waits, and not for an offline machine's", async () => {
    const held: Record<string, MachineHeld> = { [ME]: { logins: [], skill: true, default: null, gateway: null, vims: null, cli_updates: [{ provider: "codex", installed: "0.179.0", latest: "0.180.0" }] } };
    const { bar } = await show(calm, { online: [ME, OTHER], held });
    const link = bar().getByRole("link", { name: "Settings, CLI update waiting" });
    expect(link.getAttribute("href")).toBe("/settings/machines");
    expect(link.querySelector("[aria-hidden='true'].rounded-full")).not.toBeNull();
    cleanup();
    const offline = await show(calm, { online: [OTHER], held });
    expect(offline.bar().getByRole("link", { name: "Settings" }).getAttribute("href")).toBe("/settings");
  });

  it("shows no Settings mark while no release waits", async () => {
    const { bar } = await show(calm, { online: [ME, OTHER] });
    const link = bar().getByRole("link", { name: "Settings" });
    expect(link.getAttribute("href")).toBe("/settings");
    expect(link.querySelector("[aria-hidden='true'].rounded-full")).toBeNull();
  });

  it("shows no dot while every machine is online", async () => {
    const { bar } = await show(calm, { online: [ME, OTHER] });
    expect(bar().getByRole("link", { name: "Machines" }).querySelector(".bg-red-400")).toBeNull();
  });
});
