import { fireEvent, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { FactorySettings } from "./api";
import { SettingsSummary } from "./FactoryLine";
import { renderApp } from "./test-utils";

const settings: FactorySettings = { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high" };
const line = "opus · high effort · 2 runs at once · 3 gates at once · looks every 30s · feedback every 300s";

describe("SettingsSummary", () => {
  it("is one line of the settings summary followed by a Factory settings link to Settings → Factory", async () => {
    await renderApp(<SettingsSummary settings={settings} />);
    const link = await screen.findByRole("link", { name: "Factory settings" });
    expect(link.getAttribute("href")).toBe("/settings/factory");
    const row = link.parentElement!;
    expect(row.textContent).toContain(line);
    expect(row.textContent!.indexOf(line)).toBeLessThan(row.textContent!.indexOf("Factory settings"));
    // The line itself is not the link.
    expect(row.getAttribute("href")).toBeNull();
    expect(screen.queryByText(/Settings for every project/)).toBeNull();
  });

  it("has no fold or disclosure, and following the link opens no form here", async () => {
    await renderApp(<SettingsSummary settings={settings} />);
    const link = await screen.findByRole("link", { name: "Factory settings" });
    expect(screen.queryByRole("button")).toBeNull();
    fireEvent.click(link);
    expect(screen.queryByRole("form", { name: "Factory settings" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });
});
