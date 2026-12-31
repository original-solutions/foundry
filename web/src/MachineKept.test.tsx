import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Capabilities, MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import { MachineKept } from "./MachineKept";
import { ME, OTHER, sample } from "./test-fixtures";
import { json, mockFetch, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const laptop = (update?: string): MachineView => ({
  id: OTHER,
  name: "laptop",
  listed: true,
  status: "online",
  sample: update ? { ...(sample(OTHER, 1).body as object), update_ready: update } as MachineView["sample"] : null,
  workspaces: [],
});

const held = (over: Partial<MachineHeld> = {}): MachineHeld => ({
  logins: ["octo"],
  skill: true,
  default: "octo",
  gateway: { key: true, management: false },
  vims: null,
  ...over,
});

const speaking = (protocol: number): Capabilities => ({ machine_settings: protocol >= 7, hosts: protocol >= 8 });

function show(over: { machine?: MachineView; held?: MachineHeld; capabilities?: Record<string, Capabilities>; here?: string } = {}) {
  return renderApp(
    <MachineKept
      machine={over.machine ?? laptop()}
      held={"held" in over ? over.held : held()}
      capabilities={over.capabilities ?? { [OTHER]: speaking(7) }}
      here={over.here ?? ME}
    />,
  );
}

const reveal = (lower: string) => {
  if (!screen.queryByLabelText(`New ${lower}`)) fireEvent.click(screen.getByRole("button", { name: new RegExp(`^(Replace|Set) ${lower}$`) }));
};
const input = (label: string) => {
  if (label.startsWith("New ")) reveal(label.slice(4));
  else if (!screen.queryByLabelText(label)) fireEvent.click(screen.getByRole("button", { name: "Add login" }));
  return screen.getByLabelText<HTMLInputElement>(label);
};
const type = (label: string, value: string) => fireEvent.change(input(label), { target: { value } });
const value = (label: string) => input(label).value;

const noSecret = (client: { getMutationCache(): { getAll(): { state: unknown }[] }; getQueryCache(): { getAll(): { state: unknown }[] } }, secret: string) => {
  expect(JSON.stringify(client.getMutationCache().getAll().map((m) => m.state))).not.toContain(secret);
  expect(JSON.stringify(client.getQueryCache().getAll().map((q) => q.state))).not.toContain(secret);
  expect(JSON.stringify({ ...localStorage, ...sessionStorage })).not.toContain(secret);
};
const UNCONFIRMED = "Save could not be confirmed. Check laptop's page once it reports again.";

async function showLockable() {
  let setCapabilities: (p: Record<string, Capabilities>) => void = () => {};
  function Harness() {
    const [capabilities, set] = useState<Record<string, Capabilities>>({ [OTHER]: speaking(7) });
    setCapabilities = set;
    return <MachineKept machine={laptop()} held={held()} capabilities={capabilities} here={ME} />;
  }
  await renderApp(<Harness />);
  return (p: Record<string, Capabilities>) => act(() => setCapabilities(p));
}

function pending504() {
  let resolve: (r: Response) => void = () => {};
  vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>((r) => (resolve = r))));
  return () => resolve(json(504, { error: "link dropped" }));
}

describe("MachineKept", () => {
  it("locks while the machine is offline, with the values as last reported", async () => {
    await show({ capabilities: {}, held: held({ logins: ["octo", "work"] }) });
    const banner = screen.getByRole("status");
    expect(banner.textContent).toContain("laptop is offline");
    expect(banner.textContent).toContain("can be changed when it is back");
    expect(banner.textContent).toContain("as last reported");
    expect(screen.queryByRole("button", { name: /Add|Replace|Set|Make/ })).toBeNull();
    expect(screen.queryByLabelText("Token")).toBeNull();
    expect(screen.queryByRole("button", { name: /Make .* default/ })).toBeNull();
    expect(screen.getByText("octo")).toBeTruthy();
    expect(screen.getByText("set")).toBeTruthy();
  });

  it("locks on protocol 6 and offers the update only while one is ready", async () => {
    const { unmount } = await show({ capabilities: { [OTHER]: speaking(6) }, held: held({ logins: ["octo", "work"] }) });
    expect(screen.getByRole("status").textContent).toContain("Changing this from here needs a newer Foundry on laptop.");
    expect(screen.getByRole("status").textContent).not.toContain("Install the update above.");
    expect(screen.queryByLabelText("Token")).toBeNull();
    expect(screen.queryByRole("button", { name: /Make .* default/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /Replace|Set/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /^Add/ })).toBeNull();
    unmount();
    await show({ machine: laptop("v0.9.1"), capabilities: { [OTHER]: speaking(6) } });
    expect(screen.getByRole("status").textContent).toContain("Install the update above.");
  });

  it("is editable on the machine serving the page with no protocol entry", async () => {
    await show({ machine: { ...laptop(), id: ME }, capabilities: {} });
    expect(screen.getByRole("button", { name: "Add login" })).toBeTruthy();
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("takes the token and each key in a password field the browser does not fill", async () => {
    await show();
    for (const label of ["Token", "New gateway key", "New gateway management key"]) {
      const box = input(label);
      expect(box.getAttribute("type")).toBe("password");
      expect(box.getAttribute("autocomplete")).toBe("new-password");
    }
  });

  it("gives a key field no top margin, so it lines up with its button", async () => {
    await show();
    for (const label of ["New gateway key", "New gateway management key"]) {
      expect(input(label).className.split(/\s+/).filter((c) => /^m[ty]?-/.test(c))).toEqual([]);
    }
  });

  it("files a token under the login as typed without its surrounding spaces", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show();
    type("Login", " octo ");
    type("Token", "ghp_secret");
    fireEvent.click(screen.getByRole("button", { name: "Add token" }));
    await screen.findByText("Token stored for octo.");
    expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "github:octo", value: "ghp_secret" } }]);
  });

  it("sends nothing for a login of only spaces", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show();
    type("Login", "   ");
    type("Token", "ghp_secret");
    const add = screen.getByRole("button", { name: "Add token" }) as HTMLButtonElement;
    expect(add.disabled).toBe(true);
    fireEvent.submit(add.closest("form")!);
    await act(async () => {});
    expect(calls).toEqual([]);
  });

  it("says what a GitHub login may hold as soon as one is typed that it may not, and sends nothing for it", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show();
    type("Login", "Fm.User");
    type("Token", "ghp_secret");
    expect(screen.getByRole("alert").textContent).toBe("A GitHub login is letters, digits, - and _, at most 39 characters.");
    const add = screen.getByRole("button", { name: "Add token" }) as HTMLButtonElement;
    expect(add.disabled).toBe(true);
    fireEvent.submit(add.closest("form")!);
    await act(async () => {});
    expect(calls).toEqual([]);
    type("Login", "a".repeat(40));
    expect(screen.getByRole("alert")).toBeTruthy();
    type("Login", "Fm-User-1");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("takes a login with an underscore, as an Enterprise Managed User's, and files its token under it", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show();
    type("Login", "octo_acme");
    expect(screen.queryByRole("alert")).toBeNull();
    type("Token", "ghp_secret");
    const add = screen.getByRole("button", { name: "Add token" }) as HTMLButtonElement;
    expect(add.disabled).toBe(false);
    fireEvent.click(add);
    await screen.findByText("Token stored for octo_acme.");
    expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "github:octo_acme", value: "ghp_secret" } }]);
  });

  it("warns that adding a token for a login already held replaces its token", async () => {
    mockFetch(new Response(null, { status: 204 }));
    await show();
    type("Login", "octo");
    expect(screen.getByText("octo already has a token here; Add token replaces it.")).toBeTruthy();
    type("Token", "ghp_secret");
    fireEvent.click(screen.getByRole("button", { name: "Add token" }));
    await screen.findByText("Token stored for octo.");
  });

  it("drops the Make default line once the login it named is the default", async () => {
    mockFetch(new Response(null, { status: 204 }));
    let report: (h: MachineHeld) => void = () => {};
    function Harness() {
      const [now, set] = useState(held({ logins: ["octo", "work"] }));
      report = set;
      return <MachineKept machine={laptop()} held={now} capabilities={{ [OTHER]: speaking(7) }} here={ME} />;
    }
    await renderApp(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Make work default" }));
    await screen.findByText("work is the default once laptop reports again.");
    act(() => report(held({ logins: ["octo", "work"], default: "work" })));
    expect(screen.queryByText("work is the default once laptop reports again.")).toBeNull();
  });

  it("sends one request for Add token and clears both fields on success", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    const { client } = await show();
    type("Login", "octo");
    type("Token", "ghp_secret");
    fireEvent.click(screen.getByRole("button", { name: "Add token" }));
    await screen.findByText("Token stored for octo.");
    expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "github:octo", value: "ghp_secret" } }]);
    expect(value("Login")).toBe("");
    expect(value("Token")).toBe("");
    noSecret(client, "ghp_secret");
  });

  it("clears both fields on a 400, shows its text and keeps the token out of the page", async () => {
    const calls = mockFetch(json(400, { error: "the value must be one line" }));
    const { client } = await show();
    type("Login", "octo");
    type("Token", "ghp_secret");
    fireEvent.click(screen.getByRole("button", { name: "Add token" }));
    await screen.findByText("the value must be one line");
    expect(calls).toHaveLength(1);
    expect(value("Login")).toBe("");
    expect(value("Token")).toBe("");
    expect(document.body.innerHTML).not.toContain("ghp_secret");
    expect(document.body.textContent).not.toContain("ghp_secret");
    for (const input of document.querySelectorAll("input")) expect(input.value).not.toContain("ghp_secret");
    noSecret(client, "ghp_secret");
  });

  it("reads unknown for both keys, the Vims token and the notification webhook when the record has none of them", async () => {
    await show({ held: { logins: [], skill: false, default: null, gateway: null, vims: null } });
    for (const name of ["Gateway key", "Gateway management key", "Vims token", "Notification webhook"]) {
      expect(within(screen.getByRole("group", { name })).getByText("unknown")).toBeTruthy();
    }
  });

  it("reads the logins as unknown when there is no held record", async () => {
    await show({ held: undefined });
    expect(screen.getByText("GitHub login").parentElement!.textContent).toContain("unknown");
  });

  it("reports a 504 as unconfirmed", async () => {
    const calls = mockFetch(json(504, { error: "link dropped" }));
    await show();
    type("New gateway key", "k-1");
    fireEvent.click(screen.getByRole("button", { name: "Save gateway key" }));
    await screen.findByText("Save could not be confirmed. Check laptop's page once it reports again.");
    expect(value("New gateway key")).toBe("");
    expect(calls).toHaveLength(1);
  });

  it("reports no answer as unconfirmed", async () => {
    const fetcher = vi.fn(() => Promise.reject(new TypeError("Failed to fetch")));
    vi.stubGlobal("fetch", fetcher);
    await show();
    type("New gateway key", "k-1");
    fireEvent.click(screen.getByRole("button", { name: "Save gateway key" }));
    await screen.findByText("Save could not be confirmed. Check laptop's page once it reports again.");
    expect(document.body.innerHTML).not.toContain("k-1");
    expect(fetcher).toHaveBeenCalledTimes(1);
  });

  it("marks the default and sends Make default for another login", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show({ held: held({ logins: ["octo", "work"] }) });
    expect(screen.getAllByRole("button", { name: /Make .* default/ })).toHaveLength(1);
    expect(within(screen.getByText("octo").closest("li")!).getByText("default")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Make work default" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ url: `/api/machines/${OTHER}/github/default`, method: "POST", body: { login: "work" } });
    await screen.findByText("work is the default once laptop reports again.");
  });

  it("shows a refusal of Make default and not the success line", async () => {
    mockFetch(json(400, { error: "no token held for that login" }));
    await show({ held: held({ logins: ["octo", "work"] }) });
    fireEvent.click(screen.getByRole("button", { name: "Make work default" }));
    await screen.findByText("no token held for that login");
    expect(screen.queryByText(/is the default once/)).toBeNull();
  });

  it("keeps a refusal of Make default that arrives after the row was closed", async () => {
    let answer: (r: Response) => void = () => {};
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>((resolve) => (answer = resolve))));
    await show({ held: held({ logins: ["octo"], default: null }) });
    fireEvent.click(screen.getByRole("button", { name: "Add login" }));
    fireEvent.click(screen.getByRole("button", { name: "Make octo default" }));
    fireEvent.click(screen.getByRole("button", { name: "Close GitHub login" }));
    expect(screen.queryByRole("button", { name: "Make octo default" })).toBeNull();
    await act(async () => answer(json(400, { error: "no token held for that login" })));
    expect(screen.getByRole("alert").textContent).toBe("no token held for that login");
    expect(screen.queryByRole("button", { name: "Make octo default" })).toBeNull();
  });

  it("keeps a refused GitHub sign-in that arrives after the row was closed", async () => {
    let answer: (r: Response) => void = () => {};
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>((resolve) => (answer = resolve))));
    await show();
    fireEvent.click(screen.getByRole("button", { name: "Add login" }));
    fireEvent.click(screen.getByRole("button", { name: "Sign in with GitHub" }));
    fireEvent.click(screen.getByRole("button", { name: "Close GitHub login" }));
    expect(screen.queryByRole("button", { name: "Sign in with GitHub" })).toBeNull();
    await waitFor(() => expect(fetch).toHaveBeenCalledTimes(1));
    await act(async () => answer(json(409, { error: "gh is not installed on laptop" })));
    expect((await screen.findByRole("alert")).textContent).toBe("gh is not installed on laptop");
  });

  it("reports a 504 on Make default as unconfirmed", async () => {
    mockFetch(json(504, { error: "link dropped" }));
    await show({ held: held({ logins: ["octo", "work"] }) });
    fireEvent.click(screen.getByRole("button", { name: "Make work default" }));
    await screen.findByText(UNCONFIRMED);
  });

  it("sends one request for two clicks on Make default before the answer", async () => {
    const answer = pending504();
    const fetcher = vi.mocked(fetch);
    await show({ held: held({ logins: ["octo", "work"] }) });
    const make = screen.getByRole("button", { name: "Make work default" });
    fireEvent.click(make);
    fireEvent.click(make);
    expect(fetcher).toHaveBeenCalledTimes(1);
    await act(async () => answer());
    await screen.findByText(UNCONFIRMED);
  });

  it("says a default with no token is held by nobody", async () => {
    await show({ held: held({ logins: ["work"], default: "octo" }) });
    expect(screen.getByText("octo").closest("li")!.textContent).toContain("default, no token held");
  });

  it("says what a stored gateway key means for sessions", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    const { client } = await show();
    type("New gateway key", "k-1");
    fireEvent.click(screen.getByRole("button", { name: "Save gateway key" }));
    await screen.findByText(/Sessions started from now on use the new key, unless the gateway issues theirs\. Running sessions keep the old one until they end\. Revoke the old key at the gateway\./);
    expect(calls[0].body).toEqual({ name: "gateway", value: "k-1" });
    noSecret(client, "k-1");
  });

  it("clears a refused gateway key, shows the daemon's text and keeps the key out of the page", async () => {
    const calls = mockFetch(json(400, { error: "the value must be one line" }));
    const { client } = await show();
    type("New gateway key", "k-secret");
    fireEvent.click(screen.getByRole("button", { name: "Save gateway key" }));
    await screen.findByText("the value must be one line");
    expect(calls).toHaveLength(1);
    expect(screen.queryByText(/Sessions started from now on/)).toBeNull();
    expect(value("New gateway key")).toBe("");
    expect(document.body.innerHTML).not.toContain("k-secret");
    noSecret(client, "k-secret");
  });

  it("does not promise a health check when the management key store answers 204", async () => {
    mockFetch(new Response(null, { status: 204 }));
    await show();
    type("New gateway management key", "m-1");
    fireEvent.click(screen.getByRole("button", { name: "Save gateway management key" }));
    await screen.findByText("Stored.");
    expect(screen.queryByText("The next health check uses the new key.")).toBeNull();
  });

  it("says the next health check uses a stored management key", async () => {
    const calls = mockFetch(json(200, { health_check: "next" }));
    await show();
    type("New gateway management key", "m-1");
    fireEvent.click(screen.getByRole("button", { name: "Save gateway management key" }));
    await screen.findByText("The next health check uses the new key.");
    expect(calls[0].body).toEqual({ name: "gateway-management", value: "m-1" });
  });

  it("keeps Add token's unconfirmed line when the section locks while the call is out", async () => {
    const answer = pending504();
    const lock = await showLockable();
    type("Login", "octo");
    type("Token", "ghp_secret");
    fireEvent.click(screen.getByRole("button", { name: "Add token" }));
    lock({});
    expect(screen.getByRole("status").textContent).toContain("laptop is offline");
    await act(async () => answer());
    await screen.findByText(UNCONFIRMED);
    expect(screen.getByRole("status").textContent).toContain("laptop is offline");
  });

  it("keeps Add token's unconfirmed line when the section locks after the answer", async () => {
    const answer = pending504();
    const lock = await showLockable();
    type("Login", "octo");
    type("Token", "ghp_secret");
    fireEvent.click(screen.getByRole("button", { name: "Add token" }));
    await act(async () => answer());
    await screen.findByText(UNCONFIRMED);
    lock({});
    expect(screen.getByText(UNCONFIRMED)).toBeTruthy();
    expect(screen.getByText(/laptop is offline/)).toBeTruthy();
  });

  it("drops a typed but unsent token when the section locks", async () => {
    const lock = await showLockable();
    type("Login", "octo");
    type("Token", "ghp_typed");
    await lock({});
    expect(document.body.innerHTML).not.toContain("ghp_typed");
    await lock({ [OTHER]: speaking(7) });
    expect(value("Login")).toBe("");
    expect(value("Token")).toBe("");
    expect(document.body.innerHTML).not.toContain("ghp_typed");
  });

  it("drops a typed but unsent key when the section locks", async () => {
    const lock = await showLockable();
    type("New gateway key", "k-typed");
    await lock({});
    expect(document.body.innerHTML).not.toContain("k-typed");
    await lock({ [OTHER]: speaking(7) });
    expect(value("New gateway key")).toBe("");
    expect(document.body.innerHTML).not.toContain("k-typed");
  });

  describe("the Vims token", () => {
    const vimsOn = { [OTHER]: speaking(8) };
    const row = () => screen.getByRole("group", { name: "Vims token" });

    it("reads Set, Not set and unknown from held.vims", async () => {
      const { unmount } = await show({ capabilities: vimsOn, held: held({ vims: true }) });
      expect(within(row()).getByText("set")).toBeTruthy();
      expect(screen.getByRole("button", { name: "Replace Vims token" })).toBeTruthy();
      unmount();
      const second = await show({ capabilities: vimsOn, held: held({ vims: false }) });
      expect(within(row()).getByText("not set")).toBeTruthy();
      expect(screen.getByRole("button", { name: "Set Vims token" })).toBeTruthy();
      second.unmount();
      const third = await show({ capabilities: vimsOn, held: held({ vims: null }) });
      expect(within(row()).getByText("unknown")).toBeTruthy();
      third.unmount();
      await show({ capabilities: vimsOn, held: held() });
      expect(within(row()).getByText("unknown")).toBeTruthy();
    });

    it("stores the token under the name vims, clears the field and keeps the value out of the page", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      const { client } = await show({ capabilities: vimsOn, held: held({ vims: false }) });
      expect(input("New Vims token").getAttribute("type")).toBe("password");
      expect(input("New Vims token").getAttribute("autocomplete")).toBe("new-password");
      type("New Vims token", "vims-secret");
      fireEvent.click(screen.getByRole("button", { name: "Save Vims token" }));
      await screen.findByText("Stored.");
      expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "vims", value: "vims-secret" } }]);
      expect(value("New Vims token")).toBe("");
      expect(document.body.innerHTML).not.toContain("vims-secret");
      noSecret(client, "vims-secret");
    });

    it("shows the daemon's refusal, as a 503 from a link below protocol 8 gives it, and clears the field", async () => {
      mockFetch(json(503, { error: "the link to laptop is on a protocol that cannot take this" }));
      await show({ capabilities: vimsOn, held: held({ vims: true }) });
      type("New Vims token", "vims-secret");
      fireEvent.click(screen.getByRole("button", { name: "Save Vims token" }));
      await screen.findByText("the link to laptop is on a protocol that cannot take this");
      expect(value("New Vims token")).toBe("");
      expect(document.body.innerHTML).not.toContain("vims-secret");
    });

    it("is locked offline and on protocol 6 by the section, with P3's banner", async () => {
      const { unmount } = await show({ capabilities: {}, held: held({ vims: true }) });
      expect(within(row()).queryByRole("button")).toBeNull();
      expect(screen.queryByRole("button", { name: "Replace Vims token" })).toBeNull();
      expect(within(row()).getByText("set")).toBeTruthy();
      expect(screen.getByRole("status").textContent).toContain("laptop is offline");
      unmount();
      await show({ capabilities: { [OTHER]: speaking(6) }, held: held({ vims: true }) });
      expect(within(row()).queryByRole("button")).toBeNull();
      expect(screen.getByRole("status").textContent).toContain("Changing this from here needs a newer Foundry on laptop.");
    });

    it("is locked on protocol 7 with P3's older reason, while the gateway rows and logins stay editable", async () => {
      await show({ capabilities: { [OTHER]: speaking(7) }, held: held({ vims: true }) });
      expect(within(row()).queryByRole("button")).toBeNull();
      expect(screen.queryByRole("button", { name: "Replace Vims token" })).toBeNull();
      expect(within(row()).getByText("Changing this from here needs a newer Foundry on laptop.")).toBeTruthy();
      expect(within(row()).getByText("set")).toBeTruthy();
      expect(screen.getByRole("button", { name: "Replace gateway key" })).toBeTruthy();
      expect(screen.getByRole("button", { name: "Add login" })).toBeTruthy();
      expect(screen.queryByRole("status")).toBeNull();
    });

    it("is locked as older on protocol 8 while the machine's record reports no Vims flag, a v0.18.0 peer, and says unknown", async () => {
      await show({ capabilities: vimsOn, held: held() });
      expect(within(row()).queryByRole("button")).toBeNull();
      expect(within(row()).getByText("unknown")).toBeTruthy();
      expect(within(row()).getByText("Changing this from here needs a newer Foundry on laptop.")).toBeTruthy();
      expect(screen.queryByRole("status")).toBeNull();
    });

    it("offers the update on a protocol 7 machine that has one waiting", async () => {
      await show({ machine: laptop("v0.9.1"), capabilities: { [OTHER]: speaking(7) } });
      expect(within(row()).getByText(/Install the update above\./)).toBeTruthy();
    });

    it("is editable on protocol 8 and on the machine serving the page whatever its link", async () => {
      const { unmount } = await show({ capabilities: vimsOn, held: held({ vims: false }) });
      expect(input("New Vims token")).toBeTruthy();
      unmount();
      await show({ machine: { ...laptop(), id: ME }, capabilities: {} });
      expect(input("New Vims token")).toBeTruthy();
    });

    it("drops a typed but unsent token when the link falls below protocol 8", async () => {
      let setCapabilities: (p: Record<string, Capabilities>) => void = () => {};
      function Harness() {
        const [capabilities, set] = useState<Record<string, Capabilities>>({ [OTHER]: speaking(8) });
        setCapabilities = set;
        return <MachineKept machine={laptop()} held={held({ vims: false })} capabilities={capabilities} here={ME} />;
      }
      await renderApp(<Harness />);
      type("New Vims token", "vims-typed");
      await act(async () => setCapabilities({ [OTHER]: speaking(7) }));
      expect(document.body.innerHTML).not.toContain("vims-typed");
      await act(async () => setCapabilities({ [OTHER]: speaking(8) }));
      expect(value("New Vims token")).toBe("");
    });
  });

  describe("login case", () => {
    it("warns that a login held in another case has its token replaced, naming the held spelling", async () => {
      await show({ held: held({ logins: ["fm_kept_login"], default: "fm_kept_login" }) });
      type("Login", "FM_KEPT_LOGIN");
      expect(screen.getByText("fm_kept_login already has a token here; Add token replaces it.")).toBeTruthy();
      expect(screen.queryByText("FM_KEPT_LOGIN already has a token here; Add token replaces it.")).toBeNull();
    });

    it("files the token under the held spelling and names it in the status", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show({ held: held({ logins: ["fm_kept_login"], default: "fm_kept_login" }) });
      type("Login", "FM_KEPT_LOGIN");
      type("Token", "ghp_secret");
      fireEvent.click(screen.getByRole("button", { name: "Add token" }));
      await screen.findByText("Token stored for fm_kept_login.");
      expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "github:fm_kept_login", value: "ghp_secret" } }]);
    });

    it("names the exact spelling when it is held, else the first held one in sorted order", async () => {
      await show({ held: held({ logins: ["FM_KEPT_LOGIN", "fm_kept_login"], default: null }) });
      type("Login", "fm_kept_login");
      expect(screen.getByText("fm_kept_login already has a token here; Add token replaces it.")).toBeTruthy();
      type("Login", "Fm_Kept_Login");
      expect(screen.getByText("FM_KEPT_LOGIN already has a token here; Add token replaces it.")).toBeTruthy();
    });

    it("files the token under the default's own spelling when the default has no token but another case of it does", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show({ held: held({ logins: ["fm_bot"], default: "FM_BOT" }) });
      type("Login", "FM_BOT");
      expect(screen.queryByText(/already has a token here/)).toBeNull();
      type("Token", "ghp_secret");
      fireEvent.click(screen.getByRole("button", { name: "Add token" }));
      await screen.findByText("Token stored for FM_BOT.");
      expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "github:FM_BOT", value: "ghp_secret" } }]);
    });

    it("names the typed login for a login not held in any case", async () => {
      mockFetch(new Response(null, { status: 204 }));
      await show();
      type("Login", "Work");
      expect(screen.queryByText(/already has a token here/)).toBeNull();
      type("Token", "ghp_secret");
      fireEvent.click(screen.getByRole("button", { name: "Add token" }));
      await screen.findByText("Token stored for Work.");
    });
  });

  describe("clearing a gateway key", () => {
    const both = held({ gateway: { key: true, management: true } });

    it("offers Clear beside Save once a set gateway key row is open, and not before", async () => {
      await show({ held: both });
      expect(screen.queryByRole("button", { name: /^Clear/ })).toBeNull();
      reveal("gateway key");
      reveal("gateway management key");
      const key = screen.getByRole("group", { name: "Gateway key" });
      expect(within(key).getByRole("button", { name: "Save gateway key" })).toBeTruthy();
      expect(within(key).getByRole("button", { name: "Clear gateway key" }).textContent).toBe("Clear");
      const management = screen.getByRole("group", { name: "Gateway management key" });
      expect(within(management).getByRole("button", { name: "Save gateway management key" })).toBeTruthy();
      expect(within(management).getByRole("button", { name: "Clear gateway management key" }).textContent).toBe("Clear");
    });

    it("offers no Clear on a gateway key row that is not set or unknown", async () => {
      const { unmount } = await show({ held: held({ gateway: { key: false, management: false } }) });
      reveal("gateway key");
      expect(screen.queryByRole("button", { name: /^Clear/ })).toBeNull();
      unmount();
      await show({ held: held({ gateway: null }) });
      reveal("gateway key");
      expect(screen.queryByRole("button", { name: /^Clear/ })).toBeNull();
    });

    it("offers no Clear on an integration token row, set or not", async () => {
      await show({ capabilities: { [OTHER]: speaking(8) }, held: held({ gateway: { key: false, management: false }, vims: true }) });
      reveal("Vims token");
      expect(screen.getByRole("button", { name: "Save Vims token" })).toBeTruthy();
      expect(screen.queryByRole("button", { name: /^Clear/ })).toBeNull();
    });

    it("offers no Clear while the section is locked", async () => {
      await show({ capabilities: {}, held: both });
      expect(screen.queryByRole("button", { name: /^Clear/ })).toBeNull();
    });

    const clear = (lower: string) => {
      reveal(lower);
      fireEvent.click(screen.getByRole("button", { name: `Clear ${lower}` }));
      fireEvent.click(screen.getByRole("button", { name: `Confirm clear ${lower}` }));
    };
    const cleared = () => vi.mocked(fetch).mock.calls.filter(([url]) => String(url).endsWith("/secrets/clear"));

    it("asks before it clears the gateway key and sends nothing until the clear is confirmed", async () => {
      mockFetch(new Response(null, { status: 204 }));
      await show({ held: both });
      reveal("gateway key");
      fireEvent.click(screen.getByRole("button", { name: "Clear gateway key" }));
      expect(cleared()).toHaveLength(0);
      const key = screen.getByRole("group", { name: "Gateway key" });
      expect(within(key).getByText("Clear the gateway key on laptop? Unless the gateway issues keys to that machine, new sessions there will not start until a new key is stored.")).toBeTruthy();
      expect(within(key).getByRole("button", { name: "Confirm clear gateway key" }).textContent).toBe("Clear");
      fireEvent.click(within(key).getByRole("button", { name: "Cancel" }));
      expect(screen.queryByText(/^Clear the gateway key on laptop\?/)).toBeNull();
      expect(screen.queryByRole("button", { name: "Confirm clear gateway key" })).toBeNull();
      expect(screen.getByRole("button", { name: "Clear gateway key" })).toBeTruthy();
      expect(cleared()).toHaveLength(0);
    });

    it("asks before it clears the gateway management key", async () => {
      mockFetch(new Response(null, { status: 204 }));
      await show({ held: both });
      reveal("gateway management key");
      fireEvent.click(screen.getByRole("button", { name: "Clear gateway management key" }));
      expect(cleared()).toHaveLength(0);
      const management = screen.getByRole("group", { name: "Gateway management key" });
      expect(within(management).getByText("Clear the gateway management key on laptop? It cannot be restored, only replaced.")).toBeTruthy();
      expect(screen.queryByRole("button", { name: "Confirm clear gateway key" })).toBeNull();
    });

    it("clears the gateway key through the clear call the gateway URL uses", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show({ held: both });
      clear("gateway key");
      await screen.findByText("Gateway key cleared.");
      expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets/clear`, method: "POST", body: { name: "gateway" } }]);
      expect(screen.queryByRole("button", { name: "Confirm clear gateway key" })).toBeNull();
    });

    it("clears the gateway management key through the same call", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show({ held: both });
      clear("gateway management key");
      await screen.findByText("Gateway management key cleared.");
      expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets/clear`, method: "POST", body: { name: "gateway-management" } }]);
    });

    it("shows a refused clear's own text and not the success line", async () => {
      mockFetch(json(403, { error: "laptop does not take key changes from this machine" }));
      await show({ held: both });
      clear("gateway key");
      expect((await screen.findByRole("alert")).textContent).toBe("laptop does not take key changes from this machine");
      expect(screen.queryByText("Gateway key cleared.")).toBeNull();
    });

    it("says a machine that refuses the clear while its install sets the gateway URL needs a newer Foundry", async () => {
      mockFetch(json(409, { error: "the gateway URL is set by FOUNDRY_GATEWAY_URL in this machine's service environment, so it cannot be cleared here" }));
      await show({ held: both });
      clear("gateway key");
      expect((await screen.findByRole("alert")).textContent).toBe("Changing this from here needs a newer Foundry on laptop.");
    });

    it("says a machine that clears only the gateway URL needs a newer Foundry, and names an update it has ready", async () => {
      mockFetch(json(400, { error: "only gateway-url can be cleared" }));
      await show({ machine: laptop("0.9.0"), held: both });
      clear("gateway management key");
      expect((await screen.findByRole("alert")).textContent).toBe("Changing this from here needs a newer Foundry on laptop. Install the update above.");
    });

    it("reports a 504 on Clear as an unconfirmed clear", async () => {
      mockFetch(json(504, { error: "link dropped" }));
      await show({ held: both });
      clear("gateway management key");
      expect((await screen.findByRole("alert")).textContent).toBe("Clear could not be confirmed. Check laptop's page once it reports again.");
    });

    it("sends one clear for two confirms before the answer", async () => {
      const answer = pending504();
      await show({ held: both });
      reveal("gateway key");
      fireEvent.click(screen.getByRole("button", { name: "Clear gateway key" }));
      const confirm = screen.getByRole("button", { name: "Confirm clear gateway key" });
      fireEvent.click(confirm);
      fireEvent.click(confirm);
      expect((screen.getByRole("button", { name: "Clear gateway key" }) as HTMLButtonElement).disabled).toBe(true);
      expect(cleared()).toHaveLength(1);
      await act(async () => answer());
      await screen.findByText("Clear could not be confirmed. Check laptop's page once it reports again.");
    });
  });

  describe("clear confirmation focus", () => {
    const both = held({ gateway: { key: true, management: true } });
    const open = (lower: string) => {
      reveal(lower);
      const opener = screen.getByRole("button", { name: `Clear ${lower}` });
      opener.focus();
      fireEvent.click(opener);
    };

    it("moves focus to Cancel when the confirmation opens, and Cancel reads the warning", async () => {
      await show({ held: both });
      open("gateway key");
      const key = screen.getByRole("group", { name: "Gateway key" });
      const cancel = within(key).getByRole("button", { name: "Cancel" });
      expect(document.activeElement).toBe(cancel);
      const warning = "Clear the gateway key on laptop? Unless the gateway issues keys to that machine, new sessions there will not start until a new key is stored.";
      expect(document.getElementById(cancel.getAttribute("aria-describedby") ?? "")?.textContent).toBe(warning);
      const confirm = within(key).getByRole("button", { name: "Confirm clear gateway key" });
      expect(document.getElementById(confirm.getAttribute("aria-describedby") ?? "")?.textContent).toBe(warning);
    });

    it("returns focus to the row's Clear button on Cancel", async () => {
      await show({ held: both });
      open("gateway management key");
      fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Clear gateway management key" }));
    });

    it("puts focus on the row's key field once the clear is confirmed, while Clear waits for the answer", async () => {
      const answer = pending504();
      await show({ held: both });
      open("gateway key");
      fireEvent.click(screen.getByRole("button", { name: "Confirm clear gateway key" }));
      expect(document.activeElement).toBe(screen.getByLabelText("New gateway key"));
      await act(async () => answer());
      await screen.findByText("Clear could not be confirmed. Check laptop's page once it reports again.");
    });
  });

  describe("unattended work", () => {
    const on = { [OTHER]: speaking(8) };
    const row = () => screen.getByRole("group", { name: "Notification webhook" });
    const older = "Changing this from here needs a newer Foundry on laptop.";
    const unreported = "laptop has not reported what it keeps yet.";
    const unsaid = "laptop did not report whether it holds a webhook.";
    const url = "https://hooks.example.test/unique-hook-mark";

    it("reads Set with Replace, and Not set with Set, from held.notify_webhook", async () => {
      const { unmount } = await show({ capabilities: on, held: held({ notify_webhook: true }) });
      expect(within(row()).getByText("set")).toBeTruthy();
      expect(within(row()).getByRole("button", { name: "Replace notification webhook" }).textContent).toBe("Replace");
      expect(within(row()).queryByText(older)).toBeNull();
      unmount();
      await show({ capabilities: on, held: held({ notify_webhook: false }) });
      expect(within(row()).getByText("not set")).toBeTruthy();
      expect(within(row()).getByRole("button", { name: "Set notification webhook" }).textContent).toBe("Set");
      expect(within(row()).queryByText(older)).toBeNull();
    });

    it.each([
      ["its names were read", on, held({ vims: false })],
      ["it holds a Vims token", on, held({ vims: true })],
      ["it is too old to report a Vims token", { [OTHER]: speaking(7) }, held()],
    ])("reads unknown with no input and the older line while another machine's record has no webhook flag and %s", async (_, capabilities, record) => {
      await show({ capabilities, held: record });
      expect(within(row()).getByText("unknown")).toBeTruthy();
      expect(within(row()).getByText(older)).toBeTruthy();
      expect(screen.queryByLabelText("New notification webhook")).toBeNull();
      expect(within(row()).queryByRole("button")).toBeNull();
    });

    it("says another machine did not report whether it holds one, and not that it is older, while its names could not be read", async () => {
      const { unmount } = await show({ capabilities: on, held: held() });
      expect(within(row()).getByText("unknown")).toBeTruthy();
      expect(within(row()).getByText(unsaid)).toBeTruthy();
      expect(within(row()).queryByText(older)).toBeNull();
      expect(within(row()).queryByText(unreported)).toBeNull();
      expect(screen.queryByLabelText("New notification webhook")).toBeNull();
      expect(within(row()).queryByRole("button")).toBeNull();
      unmount();
      await show({ capabilities: {}, held: held() });
      expect(within(row()).queryByText(unsaid)).toBeNull();
      expect(screen.getByRole("status").textContent).toContain("laptop is offline");
    });

    it.each([
      ["no held record yet", undefined],
      ["a record with no webhook flag, as when its names could not be read", held()],
    ])("stays editable on the machine serving the page with %s, and asks for no newer Foundry", async (_, record) => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show({ here: OTHER, capabilities: {}, held: record });
      expect(within(row()).getByText("unknown")).toBeTruthy();
      expect(screen.queryByText(older)).toBeNull();
      expect(screen.queryByText(unreported)).toBeNull();
      type("New notification webhook", url);
      fireEvent.click(screen.getByRole("button", { name: "Save notification webhook" }));
      await within(row()).findByText("Stored. Only the acting coordinator posts.");
      expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "notify-webhook", value: url } }]);
    });

    it("says another machine has not reported yet, and not that it is older, while it has no held record", async () => {
      const { unmount } = await show({ capabilities: on, held: undefined });
      expect(within(row()).getByText("unknown")).toBeTruthy();
      expect(within(row()).getByText(unreported)).toBeTruthy();
      expect(within(row()).queryByText(older)).toBeNull();
      expect(within(row()).queryByRole("button")).toBeNull();
      unmount();
      await show({ capabilities: {}, held: undefined });
      expect(within(row()).queryByText(unreported)).toBeNull();
      expect(screen.getByRole("status").textContent).toContain("laptop is offline");
    });

    it("does not say that nothing is posted to it, before or after a save", async () => {
      mockFetch(new Response(null, { status: 204 }));
      await show({ capabilities: on, held: held({ notify_webhook: false }) });
      expect(screen.queryByText(/posts nothing to it/)).toBeNull();
      type("New notification webhook", url);
      fireEvent.click(screen.getByRole("button", { name: "Save notification webhook" }));
      await within(row()).findByText("Stored. Only the acting coordinator posts.");
      expect(screen.queryByText(/posts nothing to it/)).toBeNull();
    });

    it("comes after the gateway keys and the integration tokens", async () => {
      await show({ capabilities: on, held: held({ notify_webhook: false }) });
      expect(screen.getAllByRole("group").map((group) => group.getAttribute("aria-label"))).toEqual(["Gateway key", "Gateway management key", "Vims token", "Notification webhook"]);
    });

    it("shows its form only while the row is open, and forgets what was typed when it closes", async () => {
      await show({ capabilities: on, held: held({ notify_webhook: false }) });
      expect(screen.queryByLabelText("New notification webhook")).toBeNull();
      type("New notification webhook", url);
      fireEvent.click(screen.getByRole("button", { name: "Close notification webhook" }));
      expect(screen.queryByLabelText("New notification webhook")).toBeNull();
      expect(value("New notification webhook")).toBe("");
    });

    it("stores the address under notify-webhook, says who posts, clears the field and keeps the address out of the page", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      const { client } = await show({ capabilities: on, held: held({ notify_webhook: false }) });
      expect(input("New notification webhook").getAttribute("type")).toBe("password");
      type("New notification webhook", url);
      fireEvent.click(screen.getByRole("button", { name: "Save notification webhook" }));
      await within(row()).findByText("Stored. Only the acting coordinator posts.");
      expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "notify-webhook", value: url } }]);
      expect(value("New notification webhook")).toBe("");
      expect(document.body.innerHTML).not.toContain("unique-hook-mark");
      noSecret(client, url);
    });

    it("is locked offline by the section, with one line saying why", async () => {
      await show({ capabilities: {}, held: held({ notify_webhook: true }) });
      expect(within(row()).getByText("set")).toBeTruthy();
      expect(within(row()).queryByRole("button")).toBeNull();
      expect(screen.queryByLabelText("New notification webhook")).toBeNull();
      expect(within(row()).queryByText(older)).toBeNull();
      expect(screen.getByRole("status").textContent).toContain("laptop is offline");
    });
  });

  describe("session keys", () => {
    type Keys = NonNullable<MachineHeld["session_keys"]>;
    const line = () => screen.getByText(/^Session keys:/).textContent;
    const row = (name: string) => screen.getByRole("group", { name });
    const both = { key: true, management: true };

    it.each<[string, Keys]>([
      ["issued by the gateway, epoch 7", { mode: "issued", epoch: 7 }],
      ["issued by the gateway, epoch 0", { mode: "issued", epoch: 0 }],
      ["issued by the gateway, epoch unknown", { mode: "issued" }],
      ["issued or static, epoch 7", { mode: "issued_or_static", epoch: 7 }],
      ["issued or static, epoch unknown", { mode: "issued_or_static" }],
      ["static key", { mode: "static" }],
      ["static key", { mode: "static", epoch: 7, refused: "unavailable" }],
      ["refused: not-enrolled", { mode: "issued", epoch: 7, refused: "not-enrolled" }],
      ["refused: revoked", { mode: "issued_or_static", refused: "revoked" }],
    ])("reads %s", async (said, session_keys) => {
      await show({ held: held({ session_keys }) });
      expect(line()).toBe(`Session keys: ${said}`);
    });

    it("reads unknown when an older machine reports no session keys, or nothing is held", async () => {
      const { unmount } = await show({ held: held() });
      expect(line()).toBe("Session keys: unknown");
      unmount();
      await show({ held: undefined });
      expect(line()).toBe("Session keys: unknown");
    });

    it("stays while the section is locked, as last reported", async () => {
      await show({ capabilities: {}, held: held({ session_keys: { mode: "issued", epoch: 7 } }) });
      expect(line()).toBe("Session keys: issued by the gateway, epoch 7");
    });

    it("says not used on both gateway key rows in issued key mode, set or not, and still offers Clear", async () => {
      const { unmount } = await show({ capabilities: { [OTHER]: speaking(8) }, held: held({ gateway: both, vims: true, session_keys: { mode: "issued", epoch: 7 } }) });
      expect(within(row("Gateway key")).getByText("set, not used")).toBeTruthy();
      expect(within(row("Gateway management key")).getByText("set, not used")).toBeTruthy();
      expect(screen.getAllByText(/not used/)).toHaveLength(2);
      reveal("gateway key");
      reveal("gateway management key");
      expect(screen.getByRole("button", { name: "Clear gateway key" })).toBeTruthy();
      expect(screen.getByRole("button", { name: "Clear gateway management key" })).toBeTruthy();
      unmount();
      await show({ held: held({ gateway: { key: false, management: false }, session_keys: { mode: "issued", refused: "revoked" } }) });
      expect(screen.getAllByText("not set, not used")).toHaveLength(2);
    });

    it.each<[string, Keys | undefined]>([
      ["issued or static", { mode: "issued_or_static", epoch: 7 }],
      ["static", { mode: "static" }],
      ["unknown", undefined],
    ])("does not say not used while the key mode is %s", async (_, session_keys) => {
      await show({ held: held({ gateway: both, session_keys }) });
      expect(screen.queryByText(/not used/)).toBeNull();
      expect(within(row("Gateway key")).getByText("set")).toBeTruthy();
    });
  });
});

describe("the Model gateway row", () => {
  const change = () => fireEvent.click(screen.getByRole("button", { name: "Change model gateway" }));
  const close = () => fireEvent.click(screen.getByRole("button", { name: "Close model gateway" }));
  const url = () => screen.queryByLabelText<HTMLInputElement>("New gateway URL");
  const typeUrl = () => {
    fireEvent.click(within(screen.getByRole("group", { name: "Gateway URL" })).getByRole("button", { name: "Set" }));
    fireEvent.change(url()!, { target: { value: "https://gw.example.test" } });
  };
  const open = () => show({ held: held({ gateway: { key: true, management: false, url: "none" } }), capabilities: { [OTHER]: { machine_settings: true, hosts: true } } });

  it("shows a save's failure when the row was closed before the answer came", async () => {
    const answer = pending504();
    await open();
    change();
    typeUrl();
    fireEvent.click(screen.getByRole("button", { name: "Save gateway URL" }));
    close();
    expect(screen.queryByRole("group", { name: "Gateway URL" })).toBeNull();
    answer();
    expect((await screen.findByRole("alert")).textContent).toBe(UNCONFIRMED);
    change();
    expect(screen.getByRole("alert").textContent).toBe(UNCONFIRMED);
  });

  it("forgets a typed URL when the row closes", async () => {
    await open();
    change();
    typeUrl();
    close();
    change();
    expect(url()).toBeNull();
  });
});
