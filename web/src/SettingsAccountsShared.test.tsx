import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { emptyState } from "./fleet";
import type { AccountRecord } from "./generated/wire";
import { SettingsPage } from "./SettingsPage";
import { settings } from "./test-fixtures";
import { endTest, fakeDaemon, FakeSocket, json, pageProps, renderApp, withFleet } from "./test-utils";

beforeEach(() => FakeSocket.install());
afterEach(endTest);

const account = (label: string): AccountRecord => ({ id: label, owner: "w4", provider: "claude", kind: "subscription", identity: `org/${label}`, email: label, directory: `/h/${label}`, status: "ready" });
const machines = [{ id: "w4", name: "name-w4", listed: true, status: "online" as const, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] }];

describe("an edit that is open while its page is left", () => {
  it("holds the other page's edits, and its refusal is shown there", async () => {
    let answer: (response: Response) => void = () => {};
    const waiting = new Promise<Response>((resolve) => {
      answer = resolve;
    });
    const daemon = fakeDaemon({ "POST /api/accounts/disable": () => waiting });
    const { router } = await renderApp(withFleet(<SettingsPage {...pageProps({ state: { ...emptyState, synced: true, accounts: [account("work"), account("home")], settings: settings() }, machines, here: "w4" })} />), "/settings/accounts/access");
    const posts = () => daemon.reads.filter((call) => call.method === "POST");
    fireEvent.click(screen.getByRole("switch", { name: "Use Claude work" }));
    await waitFor(() => expect(posts()).toHaveLength(1));
    await act(() => router.navigate({ to: "/settings/$category", params: { category: "accounts" } }));
    const grip = (await screen.findAllByLabelText("Drag to reorder"))[0];
    expect(grip.getAttribute("aria-disabled")).toBe("true");
    fireEvent.keyDown(grip, { key: "ArrowDown" });
    expect(posts()).toHaveLength(1);
    answer(json(409, { error: "the coordinator is away" }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("the coordinator is away"));
  });

  it("no longer shows a refusal after the account pages are left", async () => {
    fakeDaemon({ "POST /api/accounts/disable": () => json(409, { error: "the coordinator is away" }) });
    const { router } = await renderApp(withFleet(<SettingsPage {...pageProps({ state: { ...emptyState, synced: true, accounts: [account("work"), account("home")], settings: settings() }, machines, here: "w4" })} />), "/settings/accounts/access");
    const open = (category: string) => act(() => router.navigate({ to: "/settings/$category", params: { category } }));
    fireEvent.click(screen.getByRole("switch", { name: "Use Claude work" }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("the coordinator is away"));
    await open("machines");
    await open("accounts");
    expect((await screen.findAllByLabelText("Drag to reorder")).length).toBe(2);
    expect(screen.queryByText(/the coordinator is away/)).toBeNull();
  });
});
