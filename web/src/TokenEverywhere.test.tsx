import { act, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Capabilities, MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import { ME, OTHER } from "./test-fixtures";
import { fakeDaemon, json, mockFetch, renderApp } from "./test-utils";
import { TokenEverywhere } from "./TokenEverywhere";

afterEach(() => vi.unstubAllGlobals());

const ATTIC = "machine-3";
const OLD = "machine-4";

const machine = (id: string, name: string, rank: number, status: MachineView["status"] = "online"): MachineView => ({ id, name, listed: true, rank, status, sample: null, workspaces: [] });

const studio = machine(ME, "studio", 0);
const laptop = machine(OTHER, "laptop", 1);
const attic = machine(ATTIC, "attic", 2, "offline");
const old = machine(OLD, "old", 3);

const holding = (logins: string[], login: string | null = logins[0] ?? null): MachineHeld => ({ logins, skill: true, default: login, gateway: null, vims: null });

const heldBy: Record<string, MachineHeld> = {
  [ME]: holding(["octo"]),
  [OTHER]: holding(["Work-Bot"]),
};

const speaking: Record<string, Capabilities> = {
  [OTHER]: { machine_settings: true, hosts: true },
  [OLD]: { machine_settings: false, hosts: false },
};

function show(over: { machines?: MachineView[]; held?: Record<string, MachineHeld> } = {}) {
  return renderApp(<TokenEverywhere machines={over.machines ?? [old, laptop, attic, studio]} held={over.held ?? heldBy} capabilities={speaking} here={ME} />);
}

const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const value = (label: string) => (screen.getByLabelText(label) as HTMLInputElement).value;
const boxes = () => within(screen.getByRole("list", { name: "Machines" })).getAllByRole<HTMLInputElement>("checkbox");
const box = (name: string) => screen.getByRole<HTMLInputElement>("checkbox", { name });
const ticked = () => boxes().filter((b) => b.checked).map((b) => b.getAttribute("aria-label"));
const add = () => screen.getByRole<HTMLButtonElement>("button", { name: /^Add token on/ });
const row = (name: string) => within(screen.getByRole("list", { name: "Machines" })).getByRole("listitem", { name });

function stored() {
  return new Response(null, { status: 204 });
}

function held() {
  let resolve: (r: Response) => void = () => {};
  const promise = new Promise<Response>((r) => (resolve = r));
  return { promise, resolve: (r: Response) => act(async () => resolve(r)) };
}

describe("TokenEverywhere", () => {
  it("lists one checkbox per machine in coordinator order, with each locked machine disabled, unticked and named for why", async () => {
    await show();
    expect(boxes().map((b) => b.getAttribute("aria-label"))).toEqual(["studio", "laptop", "attic offline", "old needs a newer Foundry"]);
    expect(box("attic offline").disabled).toBe(true);
    expect(box("attic offline").checked).toBe(false);
    expect(box("old needs a newer Foundry").disabled).toBe(true);
    expect(box("old needs a newer Foundry").checked).toBe(false);
    expect(within(row("attic")).getByText("offline")).toBeTruthy();
    expect(within(row("old")).getByText("needs a newer Foundry")).toBeTruthy();
    expect(ticked()).toEqual(["studio", "laptop"]);
  });

  it("unticks a machine that already holds the typed login and ticks every other one that can change", async () => {
    await show();
    type("Login", "octo");
    expect(boxes().map((b) => b.getAttribute("aria-label"))).toEqual(["studio already holds a token", "laptop", "attic offline", "old needs a newer Foundry"]);
    expect(ticked()).toEqual(["laptop"]);
    expect(within(row("studio")).getByText("already holds a token")).toBeTruthy();
    expect(add().textContent).toBe("Add token on 1 machine");
  });

  it("says a machine holds a login it holds in another letter case", async () => {
    await show();
    type("Login", "work-bot");
    expect(ticked()).toEqual(["studio"]);
    expect(box("laptop already holds a token").checked).toBe(false);
  });

  it("says nothing of holding until the typed login is valid", async () => {
    await show({ held: { ...heldBy, [ME]: holding(["octo."]) } });
    type("Login", "octo.");
    expect(ticked()).toEqual(["studio", "laptop"]);
    expect(screen.queryByText("already holds a token")).toBeNull();
  });

  it("does not count a machine's default login it holds no token for", async () => {
    await show({ held: { ...heldBy, [OTHER]: holding([], "octo") } });
    type("Login", "octo");
    expect(ticked()).toEqual(["laptop"]);
  });

  it("keeps a person's choice for a machine while they keep typing", async () => {
    await show();
    type("Login", "o");
    fireEvent.click(box("laptop"));
    fireEvent.click(box("studio"));
    fireEvent.click(box("studio"));
    type("Login", "oc");
    expect(ticked()).toEqual(["studio"]);
    type("Login", "octo");
    expect(ticked()).toEqual(["studio already holds a token"]);
    fireEvent.click(box("laptop"));
    type("Login", "octopus");
    expect(ticked()).toEqual(["studio", "laptop"]);
  });

  it("never ticks a locked machine", async () => {
    await show();
    fireEvent.click(box("attic offline"));
    expect(box("attic offline").checked).toBe(false);
  });

  it("takes the token in a password field the browser does not fill", async () => {
    await show();
    const input = screen.getByLabelText("Token");
    expect(input.getAttribute("type")).toBe("password");
    expect(input.getAttribute("autocomplete")).toBe("new-password");
  });

  it("names the count it sends to on its button and is disabled until a login, a token and a machine are given", async () => {
    await show();
    expect(add().textContent).toBe("Add token on 2 machines");
    expect(add().disabled).toBe(true);
    type("Login", "docs-bot");
    expect(add().disabled).toBe(true);
    type("Token", "ghp_secret");
    expect(add().disabled).toBe(false);
    fireEvent.click(box("studio"));
    expect(add().textContent).toBe("Add token on 1 machine");
    expect(add().disabled).toBe(false);
    fireEvent.click(box("laptop"));
    expect(add().textContent).toBe("Add token on 0 machines");
    expect(add().disabled).toBe(true);
    fireEvent.click(box("laptop"));
    type("Login", "   ");
    expect(add().disabled).toBe(true);
  });

  it("says what a GitHub login may hold, and sends nothing for one it may not", async () => {
    const calls = mockFetch(stored(), stored());
    await show();
    type("Login", "Fm.User");
    type("Token", "ghp_secret");
    expect(screen.getByRole("alert").textContent).toBe("A GitHub login is letters, digits, - and _, at most 39 characters.");
    expect(add().disabled).toBe(true);
    fireEvent.submit(add().closest("form")!);
    await act(async () => {});
    expect(calls).toEqual([]);
  });

  it("sends to each ticked machine in turn, in the order shown, under the spelling each holds, then clears the token and keeps the login", async () => {
    const first = held();
    const { calls } = fakeDaemon({}, first.promise, stored());
    await show();
    type("Login", " work-bot ");
    fireEvent.click(box("laptop already holds a token"));
    type("Token", "ghp_secret");
    fireEvent.click(add());
    expect(within(row("studio")).getByRole("status").textContent).toBe("Storing…");
    expect(within(row("laptop")).queryByRole("status")).toBeNull();
    expect(add().disabled).toBe(true);
    expect(calls).toHaveLength(1);
    await first.resolve(stored());
    await screen.findAllByText("Token stored.");
    await act(async () => {});
    expect(calls).toEqual([
      { url: `/api/machines/${ME}/secrets`, method: "POST", body: { name: "github:work-bot", value: "ghp_secret" } },
      { url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "github:Work-Bot", value: "ghp_secret" } },
    ]);
    expect(within(row("studio")).getByRole("status").textContent).toBe("Token stored.");
    expect(within(row("laptop")).getByRole("status").textContent).toBe("Token stored.");
    expect(value("Token")).toBe("");
    expect(value("Login")).toBe(" work-bot ");
  });

  it("goes on to the rest when one machine fails, saying each one's outcome in its tone", async () => {
    const calls = mockFetch(json(400, { error: "the token was refused" }), json(504, { error: "link dropped" }));
    await show({ machines: [studio, laptop] });
    type("Login", "docs-bot");
    type("Token", "ghp_secret");
    fireEvent.click(add());
    await within(row("laptop")).findByRole("alert");
    expect(calls).toHaveLength(2);
    const refused = within(row("studio")).getByRole("alert");
    expect(refused.textContent).toBe("the token was refused");
    expect(refused.className).toContain("text-red-300");
    const unconfirmed = within(row("laptop")).getByRole("alert");
    expect(unconfirmed.textContent).toBe("Save could not be confirmed. Check laptop's page once it reports again.");
    expect(unconfirmed.className).toContain("text-amber-300");
    expect(value("Token")).toBe("");
  });

  it("stores the rest after one machine fails", async () => {
    const calls = mockFetch(json(400, { error: "the token was refused" }), stored());
    await show({ machines: [studio, laptop] });
    type("Login", "docs-bot");
    type("Token", "ghp_secret");
    fireEvent.click(add());
    expect(await within(row("laptop")).findByText("Token stored.")).toBeTruthy();
    expect(within(row("studio")).getByRole("alert").textContent).toBe("the token was refused");
    expect(calls.map((c) => c.url)).toEqual([`/api/machines/${ME}/secrets`, `/api/machines/${OTHER}/secrets`]);
  });

  it("keeps the typed token out of the query cache and browser storage", async () => {
    mockFetch(stored(), stored());
    const { client } = await show();
    type("Login", "docs-bot");
    type("Token", "ghp_secret");
    expect(JSON.stringify(client.getQueryCache().getAll().map((q) => q.state))).not.toContain("ghp_secret");
    expect(JSON.stringify({ ...localStorage, ...sessionStorage })).not.toContain("ghp_secret");
    fireEvent.click(add());
    await screen.findAllByText("Token stored.");
    expect(JSON.stringify(client.getMutationCache().getAll().map((m) => m.state))).not.toContain("ghp_secret");
    expect(JSON.stringify({ ...localStorage, ...sessionStorage })).not.toContain("ghp_secret");
  });

  it("sends to no machine left once the section unmounts", async () => {
    const first = held();
    const { calls } = fakeDaemon({}, first.promise, stored());
    const { unmount } = await show();
    type("Login", "docs-bot");
    type("Token", "ghp_secret");
    fireEvent.click(add());
    unmount();
    await first.resolve(stored());
    await act(async () => {});
    expect(calls.map((c) => c.url)).toEqual([`/api/machines/${ME}/secrets`]);
  });

  it("forgets the outcomes once the login or token is typed again", async () => {
    mockFetch(stored(), stored());
    await show();
    type("Login", "docs-bot");
    type("Token", "ghp_secret");
    fireEvent.click(add());
    await screen.findAllByText("Token stored.");
    await act(async () => {});
    type("Token", "g");
    expect(screen.queryByText("Token stored.")).toBeNull();
  });
});
