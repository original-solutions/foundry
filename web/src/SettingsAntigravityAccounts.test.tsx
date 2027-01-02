import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emptyState, type MachineView } from "./fleet";
import { ANTIGRAVITY_ACCOUNTS_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld } from "./generated/wire";
import { SettingsAccountAccess } from "./SettingsAccountAccess";
import { SettingsAccounts } from "./SettingsAccounts";
import { chooseAction, offers, menuWords, problemLines } from "./test-accounts";
import { settings } from "./test-fixtures";
import {
  accountOption,
  accountOptions,
  endTest,
  fakeDaemon,
  type FakeDaemon,
  FakeSocket,
  isOff,
  json,
  pageProps,
  renderApp,
  type Routes,
  withFleet,
} from "./test-utils";

vi.mock("./generated/limits", async (original) => ({
  ...(await original<object>()),
  ANTIGRAVITY_ACCOUNTS_OPEN: true,
}));

vi.mock("./TerminalPane", () => ({
  TerminalPane: ({ id, machine, onEnded }: { id: string; machine: string; onEnded?: () => void }) => (
    <button type="button" onClick={onEnded}>{`terminal ${id} on ${machine}`}</button>
  ),
}));

beforeEach(() => FakeSocket.install());
afterEach(async () => {
  vi.unstubAllGlobals();
  await endTest();
});

const machine = (id: string): MachineView => ({
  id,
  name: `name-${id}`,
  listed: true,
  status: "online",
  sample: { update_refused: null, version: null, update_ready: null } as never,
  workspaces: [],
});

const agy = (extra: Partial<AgentHeld> = {}): AgentHeld =>
  ({ provider: "antigravity", version: "1.2.3", signed_in: true, accounts: true, ...extra }) as AgentHeld;

const holds = (...agents: AgentHeld[]) => ({
  logins: [],
  skill: false,
  default: null,
  gateway: null,
  vims: null,
  agents,
});

const added = (owner: string, label: string, extra: Partial<AccountRecord> = {}): AccountRecord =>
  ({
    id: `${owner}/${label.toLowerCase()}`,
    owner,
    provider: "antigravity",
    kind: "subscription",
    identity: `antigravity/${owner}-${label.toLowerCase()}`,
    email: label,
    directory: `/h/${label}`,
    status: "ready",
    ...extra,
  }) as AccountRecord;

interface PageSetup {
  accounts: AccountRecord[];
  w5?: AgentHeld;
  protocols?: Record<string, number>;
  Shown?: typeof SettingsAccounts;
}

function Page({ accounts, w5 = agy(), protocols = {}, Shown = SettingsAccounts }: PageSetup) {
  const state = {
    ...emptyState,
    synced: true,
    accounts,
    records: [],
    settings: settings({}),
    held: { w4: holds(agy()), w5: holds(w5) },
    protocol: ANTIGRAVITY_ACCOUNTS_SINCE,
    protocols: { w4: ANTIGRAVITY_ACCOUNTS_SINCE, w5: ANTIGRAVITY_ACCOUNTS_SINCE, ...protocols },
  };
  return withFleet(
    <Shown {...pageProps({ state: state as never, machines: [machine("w4"), machine("w5")], here: "w4" })} />,
  );
}

const show = (setup: PageSetup, routes: Routes = {}) => {
  const { reads } = fakeDaemon(routes);
  renderApp(<Page {...setup} />, setup.Shown ? "/settings/accounts/access" : "/settings/accounts");
  return reads;
};

const posts = (reads: FakeDaemon["reads"]) => reads.filter((call) => call.method === "POST").map((call) => call.url);

const section = async () => within(await screen.findByRole("region", { name: "Antigravity" }));

const OWN = "Use accounts that are your own. Foundry does not switch accounts when one reaches its limit.";
const MAC = /Antigravity can pause for a few seconds after you sign in\./;

const openAdd = async () => {
  fireEvent.click((await screen.findAllByRole("button", { name: /Add account$/ }))[0]);
  const modal = await screen.findByTestId("add-account-modal");
  fireEvent.click(accountOption("Antigravity"));
  return modal;
};

const signInRoutes = (state: () => object): Routes => ({
  "POST /api/machines/w5/accounts/sign-in": () => json(200, { sign_in: "s1", terminal: "t1" }),
  "POST /api/machines/w5/accounts/sign-in/s1": () => json(200, state()),
  "POST /api/machines/w5/accounts/sign-in/s1/cancel": () => json(200, {}),
});

const pick = async (label: string) => {
  const modal = await openAdd();
  fireEvent.click(accountOption("name-w5"));
  fireEvent.change(within(modal).getByRole("textbox", { name: "Label" }), { target: { value: label } });
  return modal;
};

describe("the Antigravity rows of Settings → AI accounts", () => {
  it("has the machine login on each machine and an added account on its own", async () => {
    show({ accounts: [added("w5", "Work")] });
    const antigravity = await section();
    const rows = antigravity.getAllByRole("listitem");
    expect(rows).toHaveLength(2);
    expect(within(rows[0]).getByText("Machine login")).toBeTruthy();
    expect(within(rows[1]).getByText("Work")).toBeTruthy();
    expect(antigravity.getByText("2 accounts")).toBeTruthy();
    expect(antigravity.getByLabelText("Machine login on name-w4: Signed in")).toBeTruthy();
    expect(antigravity.getByLabelText("Machine login on name-w5: Signed in")).toBeTruthy();
    expect(antigravity.getByLabelText("Work on name-w5: Signed in")).toBeTruthy();
    expect(antigravity.getByLabelText("Work on name-w4: Not added here")).toBeTruthy();
  });

  it("has no handle to drag", async () => {
    show({ accounts: [added("w5", "Work")] });
    expect((await section()).queryByRole("button", { name: /Move|Drag|Reorder/i })).toBeNull();
  });

  it("does not show an added account of a machine that does not report accounts", async () => {
    show({ accounts: [added("w5", "Work")], w5: agy({ accounts: undefined }) });
    const antigravity = await section();
    expect(antigravity.getByText("Machine login")).toBeTruthy();
    expect(antigravity.queryByText("Work")).toBeNull();
  });

  it("signs a signed out account in again from its cell", async () => {
    show({ accounts: [added("w5", "Work", { status: "signed_out" })] });
    fireEvent.click((await section()).getByLabelText("Work on name-w5: Signed out"));
    expect(await screen.findByRole("dialog", { name: "Sign in as Work" })).toBeTruthy();
  });
});

describe("what an Antigravity row offers", () => {
  it("is a sign-in and Account access for an added account, and only Account access for the machine login", async () => {
    show({ accounts: [added("w5", "Work")] });
    const [own, work] = (await section()).getAllByRole("listitem");
    expect(offers(own)).toEqual(["Account access"]);
    expect(offers(work)).toEqual(["Sign in again", "Account access"]);
    chooseAction(work, "Sign in again");
    expect(await screen.findByRole("dialog", { name: "Sign in as Work" })).toBeTruthy();
  });

  it("is an added account from the button beside the rows", async () => {
    show({ accounts: [] });
    fireEvent.click((await section()).getByRole("button", { name: "Add account for Antigravity" }));
    expect(within(await screen.findByTestId("add-account-modal")).getByText(OWN)).toBeTruthy();
  });
});

describe("signing an added Antigravity account in again", () => {
  it("asks that account's machine for that account, and offers no other machine", async () => {
    const reads = show(
      { accounts: [added("w5", "Work", { status: "signed_out" })] },
      signInRoutes(() => ({ state: "pending" })),
    );
    fireEvent.click((await section()).getByLabelText("Work on name-w5: Signed out"));
    const dialog = await screen.findByRole("dialog", { name: "Sign in as Work" });
    expect(accountOptions("Machine").map((option) => option.textContent)).toEqual([expect.stringMatching(/^name-w5/)]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Open terminal" }));
    await screen.findByText("terminal t1 on w5");
    const call = reads.find((made) => made.method === "POST" && made.url.endsWith("/accounts/sign-in"));
    expect(call?.url).toBe("/api/machines/w5/accounts/sign-in");
    expect(call?.body).toEqual({ provider: "antigravity", label: "Work" });
  });
});

describe("Antigravity accounts on a phone", () => {
  beforeEach(() => {
    vi.stubGlobal("matchMedia", (media: string) => ({
      matches: false,
      media,
      addEventListener: () => {},
      removeEventListener: () => {},
    }));
  });

  const openRow = async (label: string) => {
    const list = await screen.findByRole("list", { name: "Antigravity accounts" });
    fireEvent.keyDown(within(list).getByText(label).closest("button")!, { key: "Enter" });
    await screen.findByRole("menu");
  };

  it("offer one sign-in for a signed out account, and it is for that account", async () => {
    show({ accounts: [added("w5", "Work", { status: "signed_out" })] });
    await openRow("Work");
    expect(menuWords()).toEqual(["Sign in again on name-w5", "Account access"]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Sign in again on name-w5" }));
    expect(await screen.findByRole("dialog", { name: "Sign in as Work" })).toBeTruthy();
  });

  it("offer a ready account its sign-in again", async () => {
    show({ accounts: [added("w5", "Work")] });
    await openRow("Work");
    expect(menuWords()).toEqual(["Sign in again", "Account access"]);
  });

  it("offer the machine login's sign-in on its machine", async () => {
    show({ accounts: [added("w5", "Work")], w5: agy({ signed_in: false }) });
    await openRow("Machine login");
    expect(menuWords()).toEqual(["Sign in on name-w5", "Account access"]);
  });

  it("are signed in again and removed from Account access, where the machine login has no Remove", async () => {
    const reads = show(
      { accounts: [added("w5", "Work")], Shown: SettingsAccountAccess },
      { "POST /api/machines/w5/accounts/w5%2Fwork/remove": () => json(200, {}) },
    );
    const list = await screen.findByRole("list", { name: "Antigravity machines" });
    const rows = within(list).getAllByRole("listitem");
    expect(rows).toHaveLength(3);
    for (const own of rows.slice(0, 2)) {
      expect(within(own).getByText("Machine login")).toBeTruthy();
      expect(within(own).queryByRole("button", { name: /Remove/ })).toBeNull();
    }
    expect(within(rows[2]).getByText("Work")).toBeTruthy();
    expect(within(rows[2]).getByRole("button", { name: "Sign in again" })).toBeTruthy();
    fireEvent.click(within(rows[2]).getByRole("button", { name: "Remove" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(posts(reads)).toEqual(["/api/machines/w5/accounts/w5%2Fwork/remove"]));
  });

  it("offer Sign in for a signed out account in Account access", async () => {
    show({ accounts: [added("w5", "Work", { status: "signed_out" })], Shown: SettingsAccountAccess });
    const list = await screen.findByRole("list", { name: "Antigravity machines" });
    fireEvent.click(within(list).getByRole("button", { name: "Sign in" }));
    expect(await screen.findByRole("dialog", { name: "Sign in as Work" })).toBeTruthy();
  });
});

describe("a signed out Antigravity account under the table", () => {
  it("has a line that says where, and the machine login has none", async () => {
    show({ accounts: [added("w5", "Work", { status: "signed_out" })], w5: agy({ signed_in: false }) });
    await section();
    expect(problemLines()).toHaveLength(1);
    expect(problemLines()[0]).toContain("Signed out on name-w5.");
  });
});

describe("the Antigravity card of Account access", () => {
  const access = (accounts: AccountRecord[], routes: Routes = {}) =>
    show({ accounts, Shown: SettingsAccountAccess }, routes);

  it("signs in again and removes an added account, and never removes the machine login", async () => {
    const reads = access([added("w5", "Work")], {
      "POST /api/machines/w5/accounts/w5%2Fwork/remove": () => json(200, {}),
    });
    const card = await section();
    expect(card.getAllByText("Machine login")).toHaveLength(2);
    expect(card.getAllByRole("button", { name: /Remove/ })).toHaveLength(1);
    expect(card.getByRole("button", { name: /^Sign in again/ })).toBeTruthy();
    fireEvent.click(card.getByRole("button", { name: /Remove/ }));
    const ask = within(await screen.findByRole("alertdialog"));
    expect(ask.getByText(/Its folder on name-w5 stays/)).toBeTruthy();
    fireEvent.click(ask.getByRole("button", { name: "Remove" }));
    await waitFor(() =>
      expect(posts(reads)).toEqual(["/api/machines/w5/accounts/w5%2Fwork/remove"]),
    );
  });

  it("offers Sign in for a signed out account", async () => {
    access([added("w5", "Work", { status: "signed_out" })]);
    fireEvent.click((await section()).getByRole("button", { name: /^Sign in(?! again)/ }));
    expect(await screen.findByRole("dialog", { name: "Sign in as Work" })).toBeTruthy();
  });
});

describe("Add account for Antigravity", () => {
  it("is offered with the two things to know", async () => {
    show({ accounts: [] });
    const modal = await openAdd();
    expect(within(modal).getByText(OWN)).toBeTruthy();
    expect(within(modal).getByText(MAC)).toBeTruthy();
  });

  it("sends the label and the machine", async () => {
    const reads = show({ accounts: [] }, signInRoutes(() => ({ state: "pending" })));
    const modal = await pick("Work");
    fireEvent.click(within(modal).getByRole("button", { name: "Open terminal" }));
    await screen.findByText("terminal t1 on w5");
    const call = reads.find((made) => made.url.endsWith("/w5/accounts/sign-in"));
    expect(call?.body).toEqual({ provider: "antigravity", label: "Work" });
  });

  it.each(["Machine login", "  machine LOGIN ", "Machine login "])("refuses the label %j", async (label) => {
    show({ accounts: [] });
    const modal = await pick(label);
    const open = within(modal).getByRole<HTMLButtonElement>("button", { name: "Open terminal" });
    expect(open.disabled).toBe(true);
    expect(open.title).toMatch(/Machine login/);
  });

  it("reads Cancel until the sign-in has finished, and then Done", async () => {
    let state: object = { state: "pending" };
    show({ accounts: [] }, signInRoutes(() => state));
    const modal = await pick("Work");
    fireEvent.click(within(modal).getByRole("button", { name: "Open terminal" }));
    const terminal = await screen.findByText("terminal t1 on w5");
    const signing = within(screen.getByTestId("sign-in-terminal-modal"));
    expect(signing.getByRole("button", { name: "Cancel" })).toBeTruthy();
    expect(signing.queryByRole("button", { name: /Close|Done/ })).toBeNull();
    state = { state: "signed_in", email: "Work" };
    fireEvent.click(terminal);
    const done = within(await screen.findByTestId("signed-in-modal", {}, { timeout: 3000 }));
    expect(done.getByRole("button", { name: "Done" })).toBeTruthy();
  });

  it.each([false, true])("cancels the sign-in on Cancel, terminal ended: %s", async (ended) => {
    const reads = show({ accounts: [] }, signInRoutes(() => ({ state: "pending" })));
    const modal = await pick("Work");
    fireEvent.click(within(modal).getByRole("button", { name: "Open terminal" }));
    const terminal = await screen.findByText("terminal t1 on w5");
    if (ended) fireEvent.click(terminal);
    fireEvent.click(
      within(screen.getByTestId("sign-in-terminal-modal")).getByRole("button", { name: "Cancel" }),
    );
    await waitFor(() =>
      expect(posts(reads)).toContain("/api/machines/w5/accounts/sign-in/s1/cancel"),
    );
  });

  it("cannot pick a machine that does not report accounts", async () => {
    show({ accounts: [], w5: agy({ accounts: undefined }) });
    const modal = await openAdd();
    expect(isOff(accountOption("name-w5"))).toBe(true);
    expect(isOff(accountOption("name-w4"))).toBe(false);
    expect(
      within(modal).getByText("Antigravity accounts are not open in this Foundry yet."),
    ).toBeTruthy();
  });

  it("cannot pick a machine on an older Foundry", async () => {
    show({ accounts: [], protocols: { w5: ANTIGRAVITY_ACCOUNTS_SINCE - 1 } });
    const modal = await openAdd();
    expect(isOff(accountOption("name-w5"))).toBe(true);
    expect(
      within(modal).getByText(
        "name-w5 runs an older Foundry, which has one Antigravity login. Update it first.",
      ),
    ).toBeTruthy();
  });

  it("offers each provider once", async () => {
    show({ accounts: [] });
    await openAdd();
    expect(accountOptions("Provider").map((option) => option.textContent)).toHaveLength(4);
  });
});
