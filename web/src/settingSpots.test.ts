import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, renderHook } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { afterEach, describe, expect, it } from "vitest";
import type { FactorySettings } from "./api";
import type { MachineView } from "./fleet";
import { NO_MAX_LOAD_PER_CORE, NO_MAX_SESSIONS } from "./generated/limits";
import { settingsToFind, spotOn, useSettingsToFind, type Setting } from "./settingSpots";
import { setTheme } from "./theme";

const factory: FactorySettings = { paused: false, pool: "defer_bulk", poll_seconds: 45, feedback_seconds: 900, max_runs: 4, max_gates: 3, model: "sonnet", effort: "medium" };

const machine = (id: string, name: string, over: Partial<MachineView> = {}): MachineView =>
  ({ id, name, listed: true, status: "online", workspaces: [], ...over }) as MachineView;

const base = {
  machines: [] as MachineView[],
  notify: { cards: true, desktop: true, away: false },
  desktop: "allowed" as const,
  theme: "dark" as const,
};

const named = (all: Setting[], label: string, where?: string) => all.find((s) => s.label === label && (where === undefined || s.where === where));

describe("settingsToFind", () => {
  it("lists every factory field with the value the factory holds, each opening its row on Settings → Factory", () => {
    const all = settingsToFind({ ...base, factory });
    expect(all.filter((s) => s.where === "Factory").map((s) => [s.label, s.value])).toEqual([
      ["Claim new issues", "on"],
      ["When the model pool is spent", "Hold back issues without priority:high"],
      ["Model", "sonnet"],
      ["Effort", "medium"],
      ["Runs at once", "4"],
      ["Gates at once", "3"],
      ["Poll interval", "45"],
      ["Feedback interval", "900"],
    ]);
    expect(named(all, "Poll interval")?.href).toBe("/settings/factory#poll_seconds");
    expect(named(all, "Poll interval")?.help).toContain("How often it looks for issues to claim");
  });

  it("still lists the factory fields, without values, before the factory settings are known", () => {
    const poll = named(settingsToFind(base), "Poll interval");
    expect(poll).toBeDefined();
    expect(poll?.value).toBeUndefined();
  });

  it("lists each listed machine's three limits on that machine's page, and No limit where it has none", () => {
    const all = settingsToFind({
      ...base,
      machines: [
        machine("m1", "studio", { limits: { max_sessions: 6, max_load_per_core: 2.5, min_free_disk: 20e9 } }),
        machine("m2", "mini"),
        machine("m3", "joining", { listed: false }),
      ],
    });
    const studio = all.filter((s) => s.where === "Machines › studio");
    expect(studio.map((s) => [s.label, s.value, s.href])).toEqual([
      ["Max sessions", "6", "/settings/machines/m1#max_sessions"],
      ["Max load per core", "2.5", "/settings/machines/m1#max_load_per_core"],
      ["Min free disk (GB)", "20", "/settings/machines/m1#min_free_disk_gb"],
    ]);
    expect(named(all, "Max sessions", "Machines › mini")?.value).toBe("No limit");
    expect(all.some((s) => s.where === "Machines › joining")).toBe(false);
  });

  it("shows No limit for a limit stored at its no-limit value beside one that is set", () => {
    const all = settingsToFind({
      ...base,
      machines: [
        machine("m1", "studio", { limits: { max_sessions: 0, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 } }),
        machine("m2", "mini", { limits: { max_sessions: NO_MAX_SESSIONS, max_load_per_core: 2, min_free_disk: 0 } }),
      ],
    });
    const values = (where: string) => all.filter((s) => s.where === where).map((s) => [s.label, s.value]);
    expect(values("Machines › studio")).toEqual([
      ["Max sessions", "0"],
      ["Max load per core", "No limit"],
      ["Min free disk (GB)", "No limit"],
    ]);
    expect(values("Machines › mini")).toEqual([
      ["Max sessions", "No limit"],
      ["Max load per core", "2"],
      ["Min free disk (GB)", "No limit"],
    ]);
  });

  it("lists the Vims fields with the fleet's Vims settings", () => {
    const all = settingsToFind({ ...base, host: { vims: { kind: "vims", login: "example-vims-bot", vcpu_limit: 12, relay: true } } });
    expect(all.filter((s) => s.where === "Integrations › Vims").map((s) => [s.label, s.value, s.href])).toEqual([
      ["Login", "example-vims-bot", "/settings/integrations/vims#login"],
      ["vCPU limit", "12", "/settings/integrations/vims#vcpu_limit"],
      ["Relay", "on", "/settings/integrations/vims#relay"],
    ]);
  });

  it("lists this browser's notifications and theme as they are here", () => {
    const all = settingsToFind(base);
    expect(all.filter((s) => s.where === "Notifications").map((s) => [s.label, s.value, s.href])).toEqual([
      ["Cards in the page", "On", "/settings/notifications#cards"],
      ["Desktop alerts", "On", "/settings/notifications#desktop"],
      ["Catch-up when you come back", "Off", "/settings/notifications#away"],
    ]);
    expect(named(settingsToFind({ ...base, desktop: "blocked" }), "Desktop alerts")?.value).toBe("Blocked");
    expect(named(settingsToFind({ ...base, desktop: "ask" }), "Desktop alerts")?.value).toBe("Off");
    expect(named(settingsToFind({ ...base, desktop: "unsupported" }), "Desktop alerts")?.value).toBe("Not supported");
    expect(named(settingsToFind({ ...base, desktop: "allowed", notify: { ...base.notify, desktop: false } }), "Desktop alerts")?.value).toBe("Off");
    expect(named(all, "Theme")).toMatchObject({ where: "Appearance", value: "Dark", href: "/settings/appearance" });
    expect(named(settingsToFind({ ...base, theme: "light" }), "Theme")?.value).toBe("Light");
    expect(named(settingsToFind({ ...base, theme: "system" }), "Theme")?.value).toBe("System");
  });

  it("makes each one findable by its page, its help and its value, and opens each in its own place", () => {
    const all = settingsToFind({ ...base, factory, machines: [machine("m1", "studio"), machine("m2", "mini")] });
    expect(new Set(all.map((s) => s.href)).size).toBe(all.length);
    expect(named(all, "Model")?.words).toContain("sonnet");
    expect(named(all, "Max sessions", "Machines › mini")?.words).toContain("pauses the machine");
    expect(named(all, "Theme")?.words).toContain("light");
    expect(named(all, "Theme")?.words).toContain("system");
  });
});

describe("spotOn", () => {
  it("reads a field of that page, with or without the leading #, as a shared spot", () => {
    expect(spotOn("factory")("#poll_seconds")).toEqual({ mark: "poll_seconds", kept: false });
    expect(spotOn("notifications")("desktop")).toEqual({ mark: "desktop", kept: false });
    expect(spotOn("vims")("relay")).toEqual({ mark: "relay", kept: false });
  });

  it("reads nothing from another page's field, an unknown name or no hash", () => {
    expect(spotOn("factory")("relay")).toBeUndefined();
    expect(spotOn("notifications")("poll_seconds")).toBeUndefined();
    expect(spotOn("factory")("")).toBeUndefined();
  });
});

describe("useSettingsToFind theme choice", () => {
  afterEach(() => {
    cleanup();
    setTheme("system");
    localStorage.clear();
  });

  const found = () => {
    const client = new QueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => createElement(QueryClientProvider, { client }, children);
    const { notify, desktop } = base;
    const machines: MachineView[] = [];
    return renderHook(() => useSettingsToFind({ machines, notify, desktop }), { wrapper });
  };

  it("shows the theme this browser chose, System included, and follows a new choice", () => {
    localStorage.setItem("foundry.theme", "system");
    const { result } = found();
    expect(named(result.current, "Theme")?.value).toBe("System");
    act(() => setTheme("light"));
    expect(named(result.current, "Theme")?.value).toBe("Light");
    act(() => setTheme("system"));
    expect(named(result.current, "Theme")?.value).toBe("System");
  });
});
