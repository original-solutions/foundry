import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MachineHeld } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { SettingsNotifications } from "./SettingsNotifications";
import { ME, OTHER, settings } from "./test-fixtures";
import { fakeDaemon, pageProps, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const THIRD = "third";
const machines = [ME, OTHER, THIRD].map((id, rank): MachineView => ({ id, name: `box ${rank + 1}`, listed: true, status: "online", sample: { update_refused: null, version: null, update_ready: null }, workspaces: [], rank, acting: rank === 0 }));
const held = { [ME]: { notify_webhook: true } as MachineHeld, [OTHER]: { notify_webhook: false } as MachineHeld };

async function show(onChoose = vi.fn()) {
  const { calls } = fakeDaemon({});
  const state = { ...emptyState, synced: true, settings: settings(), held };
  await renderApp(<SettingsNotifications {...pageProps({ state, machines, here: ME, notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose } })} />);
  return { calls, onChoose };
}

describe("unattended work", () => {
  it("shows When nobody is watching below the browser choices", async () => {
    await show();
    const section = screen.getByRole("region", { name: "When nobody is watching" });
    const last = screen.getByRole("switch", { name: "Catch-up when you come back" });
    expect(last.compareDocumentPosition(section) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("says which machines hold the webhook, from what each one reports", async () => {
    await show();
    const section = within(screen.getByRole("region", { name: "When nobody is watching" }));
    expect(section.getByRole("link", { name: "box 1: holds the webhook" })).toBeDefined();
    expect(section.getByRole("link", { name: "box 2: no webhook" })).toBeDefined();
    expect(section.getByRole("link", { name: "box 3: unknown" })).toBeDefined();
  });

  it("still saves a browser choice at once, with no bar and no request", async () => {
    const { calls, onChoose } = await show();
    fireEvent.click(screen.getByRole("switch", { name: "Cards in the page" }));
    expect(onChoose).toHaveBeenCalledWith({ cards: false });
    await waitFor(() => expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull());
    expect(calls.filter((c) => c.method === "POST")).toEqual([]);
  });
});
