import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, MachineHeld, MachineSample, SharedSettings } from "./api";
import { emptyState, fleet } from "./fleet";
import { SettingsMachines } from "./SettingsMachines";
import { forgetCliUpdates } from "./CliUpdates";
import { forgetInstalls } from "./UpdateChecklist";
import { ME, OTHER, sample, settings } from "./test-fixtures";
import { json, mockFetch, pageProps, renderApp } from "./test-utils";

afterEach(() => {
  vi.unstubAllGlobals();
  forgetInstalls();
  forgetCliUpdates();
});

const laptopFirst = settings({
  machines: [
    { id: ME, name: "studio", address: "", key: "" },
    { id: OTHER, name: "laptop", address: "", key: "" },
  ],
  priority: [OTHER, ME],
});

function at(owner: string, version: number, update: Partial<Pick<MachineSample, "version" | "update_ready">> = {}): AnyRecord {
  const r = sample(owner, version) as AnyRecord & { kind: "machine_sample" };
  return { ...r, body: { ...r.body, ...update } };
}

const records = [at(ME, 1), at(OTHER, 1)];

function show(given: SharedSettings = laptopFirst, online?: string[], extra: AnyRecord[] = records) {
  const machines = fleet(extra, given, {}, online);
  return renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: given }, machines, here: ME })} />);
}

async function live(start: SharedSettings = laptopFirst) {
  let change: (next: SharedSettings) => void = () => {};
  function Live() {
    const [given, setGiven] = useState(start);
    change = setGiven;
    return <SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: given }, machines: fleet(records, given), here: ME })} />;
  }
  await renderApp(<Live />);
  return (next: SharedSettings) => act(() => change(next));
}

const order = () => screen.getByRole("list", { name: "Coordinator order" });
const names = () => within(order()).getAllByRole("listitem").map((li) => li.getAttribute("aria-label"));
const entry = (name: string) => within(order()).getByRole("listitem", { name });
const moveButton = (name: string, way: "up" | "down") => screen.getByRole<HTMLButtonElement>("button", { name: `Move ${name} ${way} in the coordinator order` });

describe("SettingsMachines", () => {
  it("names each coordinator order by its own heading when two are shown", async () => {
    const machines = fleet(records, laptopFirst);
    const props = pageProps({ state: { ...emptyState, synced: true, settings: laptopFirst }, machines, here: ME });
    await renderApp(
      <>
        <SettingsMachines {...props} />
        <SettingsMachines {...props} />
      </>,
    );
    const regions = screen.getAllByRole("region", { name: "Coordinator order" });
    expect(regions).toHaveLength(2);
    for (const region of regions) expect(region.contains(document.getElementById(region.getAttribute("aria-labelledby")!))).toBe(true);
  });

  it("holds the update checklist", async () => {
    await show(laptopFirst, undefined, [at(ME, 1, { version: "0.9.0", update_ready: "v0.9.1" }), at(OTHER, 1)]);
    const checklist = screen.getByRole("region", { name: "Install the waiting release" });
    expect(within(checklist).getByRole("checkbox", { name: "studio v0.9.1" })).toBeDefined();
  });

  it("holds the agent CLI updates right under the update checklist", async () => {
    const held: Record<string, MachineHeld> = { [OTHER]: { logins: [], skill: true, default: null, gateway: null, vims: null, cli_updates: [{ provider: "codex", installed: "0.179.0", latest: "0.180.0" }] } };
    const machines = fleet(records, laptopFirst, {}, [ME, OTHER]);
    await renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: laptopFirst, held }, machines, here: ME })} />);
    const titles = screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent);
    expect(titles.slice(titles.indexOf("Install the waiting release"))).toEqual(["Install the waiting release", "Update agent CLIs"]);
    expect(within(screen.getByRole("region", { name: "Update agent CLIs" })).getByRole("listitem", { name: "laptop Codex" })).toBeDefined();
  });

  describe("the coordinator order", () => {
    it("lists the listed machines in priority order, each linking to its page", async () => {
      await show();
      expect(names()).toEqual(["laptop", "studio"]);
      expect(within(entry("laptop")).getByRole("link", { name: "laptop" }).getAttribute("href")).toBe(`/settings/machines/${OTHER}`);
    });

    it("leaves a machine the settings do not list out of the order", async () => {
      const given = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }], priority: [ME] });
      await show(given);
      expect(names()).toEqual(["studio"]);
    });

    it("marks the machine that holds the coordinator role, not the first of the order", async () => {
      await show(laptopFirst, [ME]);
      expect(within(entry("studio")).getByText("Coordinator")).toBeDefined();
      expect(within(entry("laptop")).queryByText("Coordinator")).toBeNull();
    });

    it("posts the whole new order when a machine moves", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show();

      fireEvent.click(moveButton("laptop", "down"));

      await waitFor(() => expect(calls).toEqual([{ url: "/api/machines/priority", method: "POST", body: { order: [ME, OTHER] } }]));
    });

    it.each([
      ["laptop", "up", ["machine-2", "machine-1", "machine-3"]],
      ["desk", "up", ["machine-1", "machine-3", "machine-2"]],
      ["studio", "down", ["machine-2", "machine-1", "machine-3"]],
      ["laptop", "down", ["machine-1", "machine-3", "machine-2"]],
    ] as const)("posts the order with %s moved %s one place among three machines", async (name, way, posted) => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show(
        settings({
          machines: [
            { id: ME, name: "studio", address: "", key: "" },
            { id: OTHER, name: "laptop", address: "", key: "" },
            { id: "machine-3", name: "desk", address: "", key: "" },
          ],
          priority: [ME, OTHER, "machine-3"],
        }),
      );
      expect(names()).toEqual(["studio", "laptop", "desk"]);

      fireEvent.click(moveButton(name, way));

      await waitFor(() => expect(calls).toEqual([{ url: "/api/machines/priority", method: "POST", body: { order: posted } }]));
    });

    it("disables the top machine's up and the bottom machine's down", async () => {
      await show();
      expect(moveButton("laptop", "up").disabled).toBe(true);
      expect(moveButton("studio", "down").disabled).toBe(true);
      expect(moveButton("studio", "up").disabled).toBe(false);
    });

    it("keeps both moves disabled after a 204 until the new order arrives", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      const change = await live();
      const moves = () => screen.getAllByRole<HTMLButtonElement>("button", { name: /in the coordinator order/ });

      fireEvent.click(moveButton("laptop", "down"));
      await waitFor(() => expect(calls).toHaveLength(1));
      await act(async () => {});
      expect(moves().every((b) => b.disabled)).toBe(true);

      change(settings({ machines: laptopFirst.machines, priority: [ME, OTHER] }));
      expect(names()).toEqual(["studio", "laptop"]);
      expect(moveButton("studio", "down").disabled).toBe(false);
      expect(calls).toHaveLength(1);

      change(laptopFirst);
      expect(names()).toEqual(["laptop", "studio"]);
      expect(moves().filter((b) => b.disabled).map((b) => b.getAttribute("aria-label"))).toEqual(["Move laptop up in the coordinator order", "Move studio down in the coordinator order"]);
    });

    it("shows a refusal's error in an alert", async () => {
      mockFetch(json(422, { error: 'no machine "x" in the machine list' }));
      await show();

      fireEvent.click(moveButton("studio", "up"));

      expect((await screen.findByRole("alert")).textContent).toBe('no machine "x" in the machine list');
      expect(moveButton("studio", "up").disabled).toBe(false);
    });

    it("offers no move when fewer than two machines are listed", async () => {
      await show(settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }], priority: [ME] }));
      expect(screen.queryByRole("button", { name: /in the coordinator order/ })).toBeNull();
    });
  });

  describe("adding a machine", () => {
    const added = { code: "K7QX3M9PRT", command: "foundryd join 100.101.102.103 K7QX3M9PRT", expires_in_secs: 600, address: "100.64.0.9" };
    const nameField = () => within(screen.getByRole("dialog")).getByRole<HTMLInputElement>("textbox", { name: "Name" });
    const add = (name: string) => {
      fireEvent.click(screen.getByRole("button", { name: "Add machine" }));
      fireEvent.change(nameField(), { target: { value: name } });
      fireEvent.click(screen.getByRole("button", { name: "Add" }));
    };

    it("posts the name typed and shows the command to run on the new machine, which Copy puts on the clipboard", async () => {
      const calls = mockFetch(json(201, added));
      const writeText = vi.fn(async () => {});
      vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
      await show();

      add(" trilogy-mac ");
      expect(nameField().placeholder).toBe("Tailscale name, e.g. trilogy-mac");

      const command = await screen.findByText(added.command);
      expect(command.closest("pre, code")).not.toBeNull();
      expect(screen.getByText(/expires in 10 minutes/)).toBeDefined();
      expect(calls).toEqual([{ url: "/api/machines/add", method: "POST", body: { name: "trilogy-mac" } }]);
      fireEvent.click(screen.getByRole("button", { name: "Copy" }));
      await waitFor(() => expect(writeText).toHaveBeenCalledWith(added.command));
    });

    it("can be left by a button, before a name is added and after the command shows", async () => {
      mockFetch(json(201, added));
      await show();

      fireEvent.click(screen.getByRole("button", { name: "Add machine" }));
      fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Cancel" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

      add("trilogy-mac");
      await screen.findByText(added.command);
      fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Done" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    });

    it("offers to copy the next machine's command after the last one was copied", async () => {
      mockFetch(json(201, added), json(201, added));
      vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: async () => {} } });
      await show();

      add("trilogy-mac");
      await screen.findByText(added.command);
      fireEvent.click(screen.getByRole("button", { name: "Copy" }));
      await screen.findByRole("button", { name: "Copied" });
      fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Done" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

      add("trilogy-mini");
      await screen.findByText(added.command);
      expect(screen.getByRole("button", { name: "Copy" })).toBeDefined();
    });

    it("shows a refusal in the dialog and keeps the text", async () => {
      mockFetch(json(409, { error: 'a machine named "laptop" is already in the fleet' }));
      await show();

      add("Laptop");

      expect((await screen.findByRole("alert")).textContent).toBe('a machine named "laptop" is already in the fleet');
      expect(nameField().value).toBe("Laptop");
    });

    it("says the machine joined once it shows in the settings", async () => {
      mockFetch(json(201, added));
      const change = await live();

      add("Trilogy-Mac");
      await screen.findByText(added.command);
      expect(screen.queryByText(/joined/)).toBeNull();
      change(settings({ machines: [...laptopFirst.machines, { id: "m-3", name: "trilogy-mac", address: "100.64.0.3", key: "" }], priority: laptopFirst.priority }));

      expect((await screen.findByRole("status")).textContent).toBe("Trilogy-Mac joined");
    });

    it("says the machine joined when it lists itself under its own name at the address the typed name resolved to", async () => {
      mockFetch(json(201, { ...added, address: "100.64.0.3" }));
      const change = await live();

      add("trilogy-mac.tail459612.ts.net");
      await screen.findByText(added.command);
      change(settings({ machines: [...laptopFirst.machines, { id: "m-3", name: "trilogy-mac", address: "100.64.0.3", key: "" }], priority: laptopFirst.priority }));

      expect((await screen.findByRole("status")).textContent).toBe("trilogy-mac.tail459612.ts.net joined");
    });
  });

  describe("side by side", () => {
    const heldBy: Record<string, MachineHeld> = {
      [ME]: { logins: ["sam-rivera-bot"], skill: false, default: "sam-rivera-bot", gateway: { key: true, management: false }, vims: true },
      [OTHER]: { logins: ["sam-rivera-bot", "billing-bot"], skill: false, default: "sam-rivera-bot", gateway: { key: false, management: false }, vims: false },
    };

    function side(held: Record<string, MachineHeld> = heldBy) {
      const machines = fleet(records, laptopFirst, {}, [ME]);
      return renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: laptopFirst, held }, machines, here: ME })} />);
    }

    const table = () => screen.getByRole("table", { name: "Machines side by side" });
    const cells = (label: string) =>
      within(table())
        .getAllByRole("row")
        .find((row) => within(row).queryByRole("rowheader")?.textContent?.startsWith(label))!
        .querySelectorAll("td");

    it("has a column per machine in coordinator order, each heading linking to its page and saying when it is offline", async () => {
      await side();
      const headers = within(within(table()).getAllByRole("row")[0]).getAllByRole("columnheader").slice(1);
      expect(headers.map((h) => within(h).getByRole("link").textContent)).toEqual(["laptop", "studio"]);
      expect(within(headers[0]).getByRole("link").getAttribute("href")).toBe(`/settings/machines/${OTHER}`);
      expect(headers[0].textContent).toContain("offline");
      expect(headers[1].textContent).not.toContain("offline");
    });

    it("lines up every GitHub login, key and token the machines report", async () => {
      await side();
      expect([...cells("billing-bot")].map((c) => c.textContent)).toEqual(["held", "not held"]);
      expect([...cells("sam-rivera-bot")].map((c) => c.textContent)).toEqual(["default", "default"]);
      expect(within(table()).getByRole("rowheader", { name: /billing-bot/ }).textContent).toContain("1/2");
      expect([...cells("Gateway key")].map((c) => c.textContent)).toEqual(["Not set", "Set"]);
      expect([...cells("Vims token")].map((c) => c.textContent)).toEqual(["Not set", "Set"]);
    });

    it("links each cell to the control that changes it on that machine's page, named by its line and machine", async () => {
      await side();
      const missing = within(cells("billing-bot")[1]).getByRole("link", { name: "billing-bot on studio: not held" });
      expect(missing.getAttribute("href")).toBe(`/settings/machines/${ME}#github:billing-bot`);
      expect(within(cells("Gateway key")[0]).getByRole("link", { name: "Gateway key on laptop: Not set" }).getAttribute("href")).toBe(`/settings/machines/${OTHER}#gateway`);
      expect(within(cells("Vims token")[1]).getByRole("link", { name: "Vims token on studio: Set" }).getAttribute("href")).toBe(`/settings/machines/${ME}#vims`);
      expect(within(cells("Max sessions")[1]).getByRole("link").getAttribute("href")).toBe(`/settings/machines/${ME}#max_sessions`);
    });

    it("says when no machine reports a GitHub login", async () => {
      await side({});
      expect(within(table()).getByText("No machine reports a GitHub login.")).toBeDefined();
      expect([...cells("Gateway key")].map((c) => c.textContent)).toEqual(["unknown", "unknown"]);
    });
  });
});

describe("Token on every machine", () => {
  it("sits directly after the coordinator order, saying what it does, with a box for each machine", async () => {
    await show();
    const section = screen.getByRole("region", { name: "Token on every machine" });
    expect(screen.getByRole("region", { name: "Coordinator order" }).nextElementSibling).toBe(section);
    expect(document.getElementById(section.getAttribute("aria-describedby")!)?.textContent).toBe(
      "Store one GitHub login's token on the machines you choose. A machine's own page still sets a token for that machine alone.",
    );
    expect(within(section).getAllByRole("checkbox").map((b) => b.getAttribute("aria-label"))).toEqual(["laptop offline", "studio"]);
    expect(within(section).getByLabelText("Token").getAttribute("type")).toBe("password");
  });
});
