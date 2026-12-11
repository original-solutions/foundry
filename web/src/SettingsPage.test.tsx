import { screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { emptyState } from "./fleet";
import { SettingsPage } from "./SettingsPage";
import { settings } from "./test-fixtures";
import { json, mockFetch, pageProps, renderApp, withFleet } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const overview = { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "opus", effort: "high" }, projects: [] };

async function at(path: string, host?: { vims?: { kind: "vims"; login: string; vcpu_limit: number } }) {
  mockFetch(json(200, overview), json(200, overview), json(200, overview));
  const state = { ...emptyState, synced: true, settings: settings({ ...(host && { host }) }) };
  return renderApp(withFleet(<SettingsPage {...pageProps({ state })} />, { state }), path);
}
const nav = () => screen.getByRole("navigation", { name: "Settings" });

describe("SettingsPage integrations", () => {
  it("lists Integrations in the Fleet group after Machines, with Vims and its summary under it", async () => {
    await at("/settings/integrations", { vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 } });
    const links = within(nav()).getAllByRole("link").map((l) => l.getAttribute("href"));
    expect(links.indexOf("/settings/integrations")).toBe(links.indexOf("/settings/machines") + 1);
    expect(within(nav()).getByRole("link", { name: /^Integrations/ }).getAttribute("aria-current")).toBe("page");
    const vims = within(nav()).getByRole("link", { name: /Vims/ });
    expect(vims.getAttribute("href")).toBe("/settings/integrations/vims");
    expect(vims.textContent).toMatch(/^Vims\s*tomkaczocha · 8 vCPU$/);
  });

  it("shows the Integrations list page at /settings/integrations", async () => {
    await at("/settings/integrations");
    expect(screen.getByRole("heading", { name: "Integrations" })).toBeDefined();
    expect(screen.getAllByRole("link", { name: /Vims/ }).length).toBe(2);
  });

  it("shows the Vims page at /settings/integrations/vims, with its nav entry marked", async () => {
    await at("/settings/integrations/vims");
    expect(screen.getByRole("heading", { name: "Vims" })).toBeDefined();
    expect(screen.getByLabelText("Login")).toBeDefined();
    expect(within(nav()).getByRole("link", { name: /Vims/ }).getAttribute("aria-current")).toBe("page");
    expect(within(nav()).getByRole("link", { name: /^Integrations/ }).getAttribute("aria-current")).toBeNull();
  });
});

describe("SettingsPage schedules", () => {
  it("lists Schedules in the Fleet group directly after Projects, counted from the settings, and shows its page at /settings/schedules", async () => {
    const schedule = { project: "p1", base: "", model: "opus", prompt: "Bump the deps", when: { every: "day" as const, hour: 9, minute: 0 }, zone: "UTC", armed: 0, fired: null };
    const schedules = { s1: { ...schedule, id: "s1", name: "a", paused: false }, s2: { ...schedule, id: "s2", name: "b", paused: true } };
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => (url === "/api/schedules" ? json(200, { schedules: [{ ...schedules.s1, next: null }] }) : json(200, overview))),
    );
    const state = { ...emptyState, synced: true, settings: settings({ schedules }) };
    await renderApp(withFleet(<SettingsPage {...pageProps({ state })} />, { state }), "/settings/schedules");

    const links = within(nav()).getAllByRole("link").map((l) => l.getAttribute("href"));
    expect(links.indexOf("/settings/schedules")).toBe(links.indexOf("/settings/projects") + 1);
    const entry = within(nav()).getByRole("link", { name: /^Schedules/ });
    expect(entry.getAttribute("aria-current")).toBe("page");
    expect(entry.textContent).toContain("2 schedules · 1 paused");
    expect(screen.getByRole("heading", { name: "Schedules" })).toBeDefined();
    expect(await screen.findByRole("listitem", { name: "Bump the deps" })).toBeDefined();
  });
});

describe("SettingsPage skills", () => {
  it("lists Skills in the Fleet group directly after Schedules, counted from the settings, and shows its page at /settings/skills", async () => {
    mockFetch(json(200, overview), json(200, overview), json(200, overview));
    const skill = (id: string) => ({ id, name: id, description: "d", digest: "0".repeat(64), size: 1, files: 1 });
    const state = { ...emptyState, synced: true, settings: settings({ skills: { a: skill("a"), b: skill("b") } }) };
    await renderApp(withFleet(<SettingsPage {...pageProps({ state })} />, { state }), "/settings/skills");
    const links = within(nav()).getAllByRole("link").map((l) => l.getAttribute("href"));
    expect(links.indexOf("/settings/skills")).toBe(links.indexOf("/settings/schedules") + 1);
    const entry = within(nav()).getByRole("link", { name: /^Skills/ });
    expect(entry.getAttribute("aria-current")).toBe("page");
    expect(entry.textContent).toContain("2 skills");
    expect(screen.getByRole("heading", { name: "Skills" })).toBeDefined();
    expect(screen.getByRole("button", { name: "Add skills" })).toBeDefined();
  });

  it("adds the new lessons of held skills to the Skills summary", async () => {
    mockFetch(json(200, overview), json(200, overview), json(200, overview), json(200, overview));
    const skill = (id: string) => ({ id, name: id, description: "d", digest: "0".repeat(64), size: 1, files: 1 });
    const lesson = (id: string, exported: boolean) => ({ id, skill: "a", text: "- t", session: "s", project: null, at: 1, exported });
    const state = { ...emptyState, synced: true, settings: settings({ skills: { a: skill("a") }, lessons: { l1: lesson("l1", false), l2: lesson("l2", false), l3: lesson("l3", true) } }) };
    await renderApp(withFleet(<SettingsPage {...pageProps({ state })} />, { state }), "/settings/factory");
    expect(within(nav()).getByRole("link", { name: /^Skills/ }).textContent).toContain("1 skill · 2 new lessons");
  });
});
