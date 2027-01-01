import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MachineHeld } from "./api";
import { blockedHint, type DesktopStatus } from "./AlertsBell";
import { emptyState, type MachineView } from "./fleet";
import type { Notify } from "./notify";
import { SettingsNotifications } from "./SettingsNotifications";
import { ME, OTHER, settings } from "./test-fixtures";
import { fakeDaemon, pageProps, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const THIRD = "third";
const machines = [ME, OTHER, THIRD].map((id, rank): MachineView => ({ id, name: `box ${rank + 1}`, listed: true, status: "online", sample: { update_refused: null, version: null, update_ready: null }, workspaces: [], rank, acting: rank === 0 }));
const held = { [ME]: { notify_webhook: true } as MachineHeld, [OTHER]: { notify_webhook: false } as MachineHeld };

const row = (land: string) => within(document.querySelector<HTMLElement>(`[data-land="${land}"]`)!);

async function show(onChoose = vi.fn(), desktop: DesktopStatus = "ask", notify: Notify = { cards: true, desktop: false, away: true }) {
  const { calls } = fakeDaemon({});
  const state = { ...emptyState, synced: true, settings: settings(), held };
  await renderApp(<SettingsNotifications {...pageProps({ state, machines, here: ME, notify: { notify, desktop, onChoose } })} />);
  return { calls, onChoose };
}

describe("the notifications of this browser", () => {
  it("is the section Notifications of this browser, with nothing for every machine in it", async () => {
    await show();
    const section = within(screen.getByRole("region", { name: "Notifications" }));
    expect(section.getByText("When a session you're not looking at finishes its turn or needs you. Each one reaches you once.")).toBeDefined();
    expect(section.getAllByRole("switch").map((s) => s.getAttribute("aria-label"))).toEqual(["Cards in the page", "Desktop alerts", "Catch-up when you come back"]);
    expect(section.getByText("Always on: the tab title and icon show what needs you, and a screen reader hears each one.")).toBeDefined();
    expect(screen.queryByRole("region", { name: "When nobody is watching" })).toBeNull();
  });

  it("says On or Off beside each switch", async () => {
    await show();
    expect([row("cards"), row("desktop"), row("away")].map((r) => [r.queryByText("On") !== null, r.queryByText("Off") !== null])).toEqual([
      [true, false],
      [false, true],
      [true, false],
    ]);
  });

  it.each([
    ["ask", "Browser permission not asked yet", false],
    ["blocked", "Browser permission blocked", true],
    ["unsupported", "Browser permission not supported", true],
  ] as const)("shows the permission under Desktop alerts while it is %s", async (desktop, words, disabled) => {
    await show(vi.fn(), desktop, { cards: true, desktop: true, away: true });
    const alerts = row("desktop");
    expect(alerts.getByText(words)).toBeDefined();
    expect(alerts.getByText("Off")).toBeDefined();
    const toggle = alerts.getByRole("switch", { name: "Desktop alerts" }) as HTMLInputElement;
    expect([toggle.checked, toggle.disabled]).toEqual([false, disabled]);
    const hint = blockedHint[desktop];
    if (hint !== undefined) expect(alerts.getByText(hint)).toBeDefined();
  });

  it("says what each choice does", async () => {
    await show();
    expect(row("cards").getByText("While you're in Foundry: what Claude said or asks, to open or answer.")).toBeDefined();
    expect(row("desktop").getByText("While Foundry is in the background. Cleared when you come back.")).toBeDefined();
    expect(row("away").getByText("After two minutes away: what each session did meanwhile.")).toBeDefined();
  });

  describe("on a phone", () => {
    const phone = () => vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, media: query }));

    it("says each choice in the phone's shorter words, and keeps every switch and the line under them", async () => {
      phone();
      await show();
      expect(row("cards").getByText("While you are in Foundry.")).toBeDefined();
      expect(row("desktop").getByText("Browser permission not requested.")).toBeDefined();
      expect(row("away").getByText("Catch-up on return")).toBeDefined();
      expect(row("away").getByText("After two minutes away.")).toBeDefined();
      expect(screen.getAllByRole("switch").map((s) => s.getAttribute("aria-label"))).toEqual(["Cards in the page", "Desktop alerts", "Catch-up when you come back"]);
      expect(screen.getByText("Always on: the tab title and icon show what needs you, and a screen reader hears each one.")).toBeDefined();
    });

    it.each(["blocked", "unsupported"] as const)("keeps the words and the disabled switch of %s desktop alerts", async (desktop) => {
      phone();
      await show(vi.fn(), desktop);
      expect(row("desktop").getByText(blockedHint[desktop]!)).toBeDefined();
      expect(row("desktop").getByText(/^Browser permission (blocked|not supported)$/)).toBeDefined();
      expect(row("desktop").getByRole("switch").matches(":disabled")).toBe(true);
    });
  });

  it("says nothing about the permission once the browser allows desktop alerts", async () => {
    await show(vi.fn(), "allowed", { cards: true, desktop: true, away: true });
    expect(row("desktop").getByText("On")).toBeDefined();
    expect(screen.queryByText(/Browser permission/)).toBeNull();
  });

  it("still saves a browser choice at once, with no bar and no request", async () => {
    const { calls, onChoose } = await show();
    fireEvent.click(screen.getByRole("switch", { name: "Cards in the page" }));
    expect(onChoose).toHaveBeenCalledWith({ cards: false });
    await waitFor(() => expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull());
    expect(calls.filter((c) => c.method === "POST")).toEqual([]);
  });
});
