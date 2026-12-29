import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Composer, useCreateWorkspace } from "./Composer";
import { emptyState } from "./fleet";
import { ANTIGRAVITY_SINCE } from "./generated/limits";
import type { AccountRecord, AccountSettings } from "./generated/wire";
import { settings } from "./test-fixtures";
import { fakeDaemon, FakeSocket, json, renderApp, withFleet } from "./test-utils";

beforeEach(() => {
  localStorage.clear();
  FakeSocket.install();
});
afterEach(() => vi.unstubAllGlobals());

const NOTICE = "No Claude account is signed in on studio.";
const demo = { id: "p1", name: "demo", repo: "/tmp/demo.git" };
const machines = [
  { id: "m1", name: "studio", online: true },
  { id: "m2", name: "laptop", online: true },
];
const views = machines.map(({ id, name }) => ({ id, name, listed: true, status: "online" as const, sample: null, workspaces: [] }));
const held = { logins: [], skill: false, default: null, gateway: null, vims: null, agents: [{ provider: "codex" as const, models: [{ model: "gpt-5-codex", efforts: ["low"] }] }] };
const loggedOut = { id: "claude_logged_out:m1", kind: "claude_logged_out", project: null, machine: "m1", machine_name: "studio", what: "not logged in", todo: "log in", terminal: null, issue_url: null, pr_url: null, retryable: false };
const account = (over: Partial<AccountRecord> = {}): AccountRecord => ({ owner: "m1", id: "a1", provider: "claude", identity: "org/me@example.com", email: "me@example.com", directory: "/d", default_login: false, status: "ready", version: 1, ...over }) as AccountRecord;

function Box({ accounts, shared }: { accounts: AccountRecord[]; shared?: AccountSettings }) {
  const launch = useCreateWorkspace();
  const given = settings({ accounts: shared });
  return withFleet(<Composer id="task" projects={[demo]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Close" settings={given} held={held} />, {
    state: { ...emptyState, synced: true, settings: given, accounts, held: { m1: held, m2: held }, protocol: ANTIGRAVITY_SINCE, protocols: { m2: ANTIGRAVITY_SINCE } },
    here: "m1",
    machines: views,
  });
}

function daemon(items: (typeof loggedOut & { unchecked?: boolean })[] = [loggedOut]) {
  return fakeDaemon({
    "/api/machines": () => json(200, { me: "m1", machines }),
    "/api/attention": () => json(200, { items }),
    "/api/workspaces": () => json(201, { id: "w9" }),
    "/api/workspaces/w9/sessions": () => json(201, { id: "s9" }),
  }).reads;
}
const show = (accounts: AccountRecord[] = [], shared?: AccountSettings) => renderApp(<Box accounts={accounts} shared={shared} />);
const asked = (calls: { url: string }[]) => waitFor(() => expect(calls.some((c) => c.url.endsWith("/api/attention"))).toBe(true));
const settle = () => new Promise((done) => setTimeout(done, 20));

describe("the composer on a machine with no Claude sign-in", () => {
  it("says so before a start, with Sign in opening the sign-in on that machine", async () => {
    daemon();
    await show();
    const notice = await screen.findByText(NOTICE);
    expect(notice.getAttribute("role")).toBe("status");
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByRole("radio", { name: "studio" }).getAttribute("aria-checked")).toBe("true");
    expect(dialog.getByRole("button", { name: "Open sign-in terminal" })).toBeDefined();
  });

  it("still starts, since the daemon asks Claude Code again at each start", async () => {
    const calls = daemon();
    await show();
    await screen.findByText(NOTICE);
    fireEvent.change(document.getElementById("task") as HTMLElement, { target: { value: "look" } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls.some((c) => c.url.endsWith("/sessions"))).toBe(true));
  });

  it("says so when the machine's only account is disabled", async () => {
    daemon();
    await show([account()], { providers: { claude: { disabled: ["org/me@example.com"] } } } as AccountSettings);
    expect(await screen.findByText(NOTICE)).toBeDefined();
  });

  it("says so when the machine's only account is its default login, signed out", async () => {
    daemon();
    await show([account({ default_login: true, status: "signed_out" })]);
    expect(await screen.findByText(NOTICE)).toBeDefined();
  });

  it.each([
    ["another account is listed beside the signed-out default login", [account({ default_login: true, status: "signed_out" }), account({ id: "a2", identity: "org/b@example.com" })]],
    ["the signed-out account is not the default login", [account({ status: "signed_out" })]],
    ["the default login is at its limit", [account({ default_login: true, status: "at_limit" })]],
  ])("says nothing when %s", async (_, accounts) => {
    const calls = daemon();
    await show(accounts);
    await asked(calls);
    await settle();
    expect(screen.queryByText(NOTICE)).toBeNull();
  });

  it("says so when the only account is on another machine", async () => {
    daemon();
    await show([account({ owner: "m2" })]);
    expect(await screen.findByText(NOTICE)).toBeDefined();
  });

  it("says nothing once an account is signed in there, whatever the default login says", async () => {
    const calls = daemon();
    await show([account()]);
    await asked(calls);
    await settle();
    expect(screen.queryByText(NOTICE)).toBeNull();
  });

  it("says nothing while the machine does not report its login as out, as behind a gateway", async () => {
    const calls = daemon([]);
    await show();
    await asked(calls);
    await settle();
    expect(screen.queryByText(NOTICE)).toBeNull();
  });

  it("says nothing while the machine's login could not be checked", async () => {
    const calls = daemon([{ ...loggedOut, unchecked: true }]);
    await show();
    await asked(calls);
    await settle();
    expect(screen.queryByText(NOTICE)).toBeNull();
  });

  it("says nothing where the task runs elsewhere or on Codex", async () => {
    daemon();
    await show();
    await screen.findByText(NOTICE);
    const machine = await screen.findByRole("combobox", { name: "Machine" });
    for (const elsewhere of ["m2", "choose"]) {
      fireEvent.change(machine, { target: { value: elsewhere } });
      expect(screen.queryByText(/No Claude account is signed in/)).toBeNull();
    }
    fireEvent.change(machine, { target: { value: "" } });
    expect(screen.getByText(NOTICE)).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: /^Model/ }));
    fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name: "Codex" }));
    expect(screen.queryByText(NOTICE)).toBeNull();
  });
});
