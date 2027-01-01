import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, MachineHeld, MachineSample, SharedSettings } from "./api";
import { emptyState, fleet } from "./fleet";
import { FLEET_LIMITS_SINCE, NO_MAX_LOAD_PER_CORE } from "./generated/limits";
import { SettingsMachines } from "./SettingsMachines";
import { forgetCliUpdates } from "./CliUpdates";
import { forgetInstalls } from "./UpdateChecklist";
import { ME, OTHER, sample, settings } from "./test-fixtures";
import { fakeDaemon, json, mockFetch, pageProps, renderApp, resizable } from "./test-utils";
import { TelemetryContext } from "./FleetView";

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
const grip = (name: string) => screen.getByRole("button", { name: new RegExp(`^Reorder ${name},`) });
const press = (name: string, way: "up" | "down") => fireEvent.keyDown(grip(name), { key: way === "up" ? "ArrowUp" : "ArrowDown" });

describe("SettingsMachines", () => {
  it("holds the update checklist", async () => {
    await show(laptopFirst, undefined, [at(ME, 1, { version: "0.9.0", update_ready: "v0.9.1" }), at(OTHER, 1)]);
    const checklist = screen.getByRole("region", { name: "Install the waiting release" });
    expect(within(checklist).getByRole("checkbox", { name: "studio v0.9.1" })).toBeDefined();
  });

  it("keeps an install's result on the page once no release is waiting, until Done", async () => {
    mockFetch(new Response(null, { status: 202 }));
    let change: (next: AnyRecord[]) => void = () => {};
    function Live() {
      const [given, setGiven] = useState([at(ME, 1, { version: "0.9.0", update_ready: "v0.9.1" }), at(OTHER, 1, { version: "0.9.1" })]);
      change = setGiven;
      return <SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: laptopFirst }, machines: fleet(given, laptopFirst, {}, [ME, OTHER]), here: ME })} />;
    }
    await renderApp(<Live />);
    fireEvent.click(within(screen.getByRole("region", { name: "Install the waiting release" })).getByRole("button", { name: /^Install/ }));
    await screen.findByRole("list", { name: "Installs" });
    act(() => change([at(ME, 2, { version: "0.9.1" }), at(OTHER, 1, { version: "0.9.1" })]));
    expect(within(screen.getByRole("list", { name: "Installs" })).getByText(/Running v?0\.9\.1/)).toBeDefined();
    expect(screen.queryByRole("region", { name: "Release" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    expect(screen.queryByRole("list", { name: "Installs" })).toBeNull();
    expect(screen.getByRole("region", { name: "Release" })).toBeDefined();
  });

  it("lands on a fleet limit's field from a link that names it", async () => {
    const path = "/settings/machines#max_sessions";
    const machines = fleet(records, laptopFirst, {}, [ME, OTHER]);
    await renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: laptopFirst, protocol: FLEET_LIMITS_SINCE }, machines, here: ME })} />, path);
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("spinbutton", { name: "Max sessions for all machines" })));
  });

  it("holds the agent CLI updates right under the update checklist", async () => {
    const held: Record<string, MachineHeld> = { [OTHER]: { logins: [], skill: true, default: null, gateway: null, vims: null, cli_updates: [{ provider: "codex", installed: "0.179.0", latest: "0.180.0" }] } };
    const machines = fleet([at(ME, 1, { version: "0.9.0", update_ready: "v0.9.1" }), at(OTHER, 1)], laptopFirst, {}, [ME, OTHER]);
    await renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: laptopFirst, held }, machines, here: ME })} />);
    const titles = screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent);
    expect(titles.slice(titles.indexOf("Install the waiting release"))).toEqual(["Install the waiting release", "Update agent CLIs", "Other hosts", "Credentials"]);
    expect(within(screen.getByRole("region", { name: "Update agent CLIs" })).getByRole("listitem", { name: "laptop Codex" })).toBeDefined();
  });

  describe("the coordinator order", () => {
    it("lists the listed machines in priority order, each linking to its page", async () => {
      await show();
      expect(names()).toEqual(["laptop", "studio"]);
      expect(within(entry("laptop")).getByRole("link", { name: "laptop" }).getAttribute("href")).toBe(`/settings/machines/${OTHER}`);
    });

    it("lists a machine the settings do not hold after the ranked ones, with no place in the order", async () => {
      const given = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: "machine-3", name: "desk", address: "", key: "" }], priority: [ME, "machine-3"] });
      await show(given);
      expect(names()).toEqual(["studio", "desk", OTHER]);
      expect(within(entry(OTHER)).queryByRole("button", { name: /^Reorder/ })).toBeNull();
    });

    it("marks the machine that holds the coordinator role, not the first of the order", async () => {
      await show(laptopFirst, [ME]);
      expect(within(entry("studio")).getByText("Coordinator")).toBeDefined();
      expect(within(entry("laptop")).queryByText("Coordinator")).toBeNull();
    });

    it("posts the whole new order when a machine moves", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show();

      press("laptop", "down");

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

      press(name, way);

      await waitFor(() => expect(calls).toEqual([{ url: "/api/machines/priority", method: "POST", body: { order: posted } }]));
    });

    it("sends nothing for the top machine moved up or the bottom machine moved down", async () => {
      const calls = mockFetch();
      await show();
      press("laptop", "up");
      press("studio", "down");
      await act(async () => {});
      expect(calls).toEqual([]);
    });

    it("posts the order when a machine is dropped on another", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show();
      fireEvent.dragStart(grip("studio"));
      fireEvent.dragOver(entry("laptop"));
      fireEvent.drop(entry("laptop"));
      await waitFor(() => expect(calls).toEqual([{ url: "/api/machines/priority", method: "POST", body: { order: [ME, OTHER] } }]));
    });

    it("takes no other move after a 204 until the new order arrives", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }), new Response(null, { status: 204 }));
      const change = await live();
      press("laptop", "down");
      await waitFor(() => expect(calls).toHaveLength(1));
      await act(async () => {});
      expect(grip("laptop").getAttribute("aria-disabled")).toBe("true");
      press("laptop", "down");
      await act(async () => {});
      expect(calls).toHaveLength(1);

      change(settings({ machines: laptopFirst.machines, priority: [ME, OTHER] }));
      expect(names()).toEqual(["studio", "laptop"]);
      expect(grip("laptop").getAttribute("aria-disabled")).toBeNull();
      press("laptop", "up");
      await waitFor(() => expect(calls).toHaveLength(2));
    });

    it("shows a refusal's error in an alert", async () => {
      mockFetch(json(422, { error: 'no machine "x" in the machine list' }));
      await show();

      press("studio", "up");

      expect((await screen.findByRole("alert")).textContent).toBe('no machine "x" in the machine list');
      expect(grip("studio").getAttribute("aria-disabled")).toBeNull();
    });

    it("offers no move when fewer than two machines are listed", async () => {
      await show(settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }], priority: [ME] }));
      expect(screen.queryByRole("button", { name: /^Reorder/ })).toBeNull();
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

    describe("while the window crosses the phone's width", () => {
      const onPhone = () => screen.queryByRole("group", { name: "Fleet summary", hidden: true }) !== null;

      it("keeps the command, which is shown once", async () => {
        const widen = resizable();
        mockFetch(json(201, added));
        await show();
        add("trilogy-mac");
        await screen.findByText(added.command);
        widen(false);
        expect(onPhone()).toBe(true);
        expect(screen.getByText(added.command)).toBeDefined();
        expect(screen.getByText("Waiting for trilogy-mac to join…")).toBeDefined();
        widen(true);
        expect(onPhone()).toBe(false);
        expect(screen.getByText(added.command)).toBeDefined();
        fireEvent.click(screen.getByRole("button", { name: "Done" }));
        await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      });

      it("shows the command that arrives after it, from a dialog opened on the phone", async () => {
        const widen = resizable();
        let answer: (response: Response) => void = () => {};
        fakeDaemon({ "POST /api/machines/add": () => new Promise<Response>((resolve) => (answer = resolve)) });
        await show();
        widen(false);
        add("trilogy-mac");
        await waitFor(() => expect(screen.getByRole<HTMLButtonElement>("button", { name: "Add" }).disabled).toBe(true));
        widen(true);
        expect(onPhone()).toBe(false);
        expect(nameField().value).toBe("trilogy-mac");
        act(() => answer(json(201, added)));
        expect(await screen.findByText(added.command)).toBeDefined();
      });

      it("keeps the name and why it was refused", async () => {
        const widen = resizable();
        mockFetch(json(409, { error: 'a machine named "laptop" is already in the fleet' }));
        await show();
        add("Laptop");
        await screen.findByRole("alert");
        widen(false);
        expect(screen.getByRole("alert").textContent).toBe('a machine named "laptop" is already in the fleet');
        expect(nameField().value).toBe("Laptop");
      });
    });

    it("gives the focus back to its button, on a computer and on a phone", async () => {
      const widen = resizable();
      await show();
      for (const wide of [true, false]) {
        widen(wide);
        const opener = screen.getByRole("button", { name: "Add machine" });
        expect(opener.getAttribute("aria-haspopup")).toBe("dialog");
        opener.focus();
        fireEvent.click(opener);
        fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
        await waitFor(() => expect(document.activeElement).toBe(opener));
      }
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
});

describe("the fleet's limits", () => {
  const defaults = { max_sessions: 2, max_load_per_core: 2, min_free_disk: 50_000_000_000 };
  const given = { ...laptopFirst, fleet_limits: defaults, limits: { [OTHER]: { max_sessions: 3, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 } } };
  const limit = (label: string) => screen.getByLabelText<HTMLInputElement>(`${label} for all machines`);
  const bar = () => screen.queryByRole("region", { name: "Unsaved changes" });

  it("shows the fleet's value in each header control and marks what a machine overrides", async () => {
    await show(given);
    expect([limit("Max sessions").value, limit("Max load per core").value, limit("Min free disk (GB)").value]).toEqual(["2", "2.0", "50"]);
    expect(entry("laptop").textContent).toContain("Max sessions: 3");
    expect(entry("laptop").textContent).toContain("Max load per core: fleet default");
    expect(entry("studio").textContent).toContain("Max sessions: fleet default");
  });

  it("shows a sample that came after the page loaded, and marks a machine over the fleet's load or under its disk limit", async () => {
    const machines = fleet(records, given, {}, [ME, OTHER]);
    let latest = {};
    const listeners = new Set<() => void>();
    let snapshot = { samples: {}, latest };
    const store = { subscribe: (l: () => void) => (listeners.add(l), () => void listeners.delete(l)), getSnapshot: () => snapshot };
    const hear = (extra: Parameters<typeof sample>[2]) =>
      act(() => {
        latest = { [ME]: sample(ME, 2 + listeners.size + Object.keys(latest).length, extra) };
        snapshot = { samples: {}, latest };
        listeners.forEach((l) => l());
      });
    await renderApp(
      <TelemetryContext.Provider value={store}>
        <SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: given, records }, machines, here: ME })} />
      </TelemetryContext.Provider>,
    );
    const facts = () => within(entry("studio")).getByText(/^\d+ sessions? · /);

    hear({ sessions: 1, load: 1.9, disk: 60e9 });
    expect(facts().textContent).toContain("1 session");
    expect(facts().textContent).toContain("1.90 load");
    expect(facts().textContent).not.toContain("GB free");
    expect(facts().className).not.toContain("--set-err");

    hear({ sessions: 6, load: 2, disk: 60e9 });
    expect(facts().textContent).toContain("6 sessions");
    expect(facts().className).toContain("--set-err");

    hear({ sessions: 1, load: 0.1, disk: 10e9 });
    expect(facts().textContent).toContain("10 GB free");
    expect(facts().className).toContain("--set-err");
  });

  it("says on a machine's row how many compiles wait for memory", async () => {
    const waiting = records.map((r) => (r.kind === "machine_sample" && r.owner === ME ? { ...r, body: { ...r.body, compiles_waiting: 2 } } : r)) as typeof records;
    const machines = fleet(waiting, given, {}, [ME, OTHER]);
    await renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: given, records: waiting }, machines, here: ME })} />);
    expect(entry("studio").textContent).toContain("2 compiles wait for memory");
    expect(entry("laptop").textContent).not.toContain("for memory");
  });

  it("marks an edited limit, and marks it stale once the saved value moves under the edit", async () => {
    const change = await live(given);
    const cell = (label: string) => limit(label).closest("[data-row]")!;
    fireEvent.change(limit("Max sessions"), { target: { value: "5" } });
    expect([cell("Max sessions").hasAttribute("data-changed"), cell("Max sessions").hasAttribute("data-moved")]).toEqual([true, false]);
    expect(cell("Max load per core").hasAttribute("data-changed")).toBe(false);
    change({ ...given, seq: 9, fleet_limits: { ...defaults, max_sessions: 3 } });
    expect(cell("Max sessions").hasAttribute("data-moved")).toBe(true);
    expect(cell("Max load per core").hasAttribute("data-moved")).toBe(false);
  });

  it("changes nothing until saved, then sends all three in one request", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(given);
    fireEvent.click(screen.getByRole("button", { name: "Raise Max sessions for all machines" }));
    expect(bar()?.textContent).toContain("Max sessions 2 → 3");
    expect(calls).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: "/api/machines/limits", method: "POST", body: { max_sessions: 3, max_load_per_core: 2, min_free_disk_gb: 50 } }]);
    expect(limit("Max sessions").value).toBe("3");
  });

  it("sends a blank limit as none", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(given);
    fireEvent.change(limit("Min free disk (GB)"), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(calls[0]?.body).toEqual({ max_sessions: 2, max_load_per_core: 2, min_free_disk_gb: null }));
  });

  it("keeps a refused change with the daemon's reason", async () => {
    mockFetch(json(422, { error: "the maximum load per core is a number above 0", field: "max_load_per_core" }));
    await show(given);
    fireEvent.change(limit("Max load per core"), { target: { value: "0" } });
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    expect((await screen.findByRole("alert")).textContent).toBe("the maximum load per core is a number above 0");
    expect(limit("Max load per core").value).toBe("0");
  });

  it("locks the controls and says why while the acting coordinator is too old", async () => {
    const machines = fleet(records, given, {}, [ME, OTHER]).map((m) => ({ ...m, acting: m.id === OTHER }));
    const state = { ...emptyState, synced: true, settings: given, protocol: FLEET_LIMITS_SINCE, protocols: { [OTHER]: FLEET_LIMITS_SINCE - 1 } };
    await renderApp(<SettingsMachines {...pageProps({ state, machines, here: ME })} />);
    expect(limit("Max sessions").disabled).toBe(true);
    expect(screen.getByText(`A limit for every machine can be edited once the acting coordinator speaks protocol ${FLEET_LIMITS_SINCE}`)).toBeDefined();
  });
});

describe("unsaved fleet limits", () => {
  const sessions = () => screen.getByRole<HTMLInputElement>("spinbutton", { name: "Max sessions for all machines" });
  const given: SharedSettings = { ...laptopFirst, fleet_limits: { max_sessions: 2, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 } };
  const page = () => <SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: given, protocol: FLEET_LIMITS_SINCE }, machines: fleet(records, given, {}, [ME, OTHER]), here: ME })} />;

  it("asks before leaving, and Cancel stays with the edit", async () => {
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    await renderApp(page(), "/settings/machines");
    fireEvent.click(within(entry("laptop")).getByRole("link", { name: "laptop" }));
    await waitFor(() => expect(confirm).not.toHaveBeenCalled());
    fireEvent.change(sessions(), { target: { value: "3" } });
    fireEvent.click(within(entry("studio")).getByRole("link", { name: "studio" }));
    await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
    expect(sessions().value).toBe("3");
    confirm.mockRestore();
  });

  it("goes back to the saved limit on Discard", async () => {
    await renderApp(page(), "/settings/machines");
    fireEvent.change(sessions(), { target: { value: "3" } });
    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    expect(sessions().value).toBe("2");
    expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull();
  });
});

describe("a paused machine's row", () => {
  it("reads No new sessions while it runs none, and its live numbers while it runs some", async () => {
    const paused = { ...laptopFirst, paused: [OTHER] };
    const running = (sessions: number) => {
      const held = [at(ME, 1), sample(OTHER, 1, { sessions })];
      return renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: paused, records: held }, machines: fleet(held, paused, {}, [ME, OTHER]), here: ME })} />);
    };
    const idle = await running(0);
    expect(within(entry("laptop")).getByText("No new sessions")).toBeDefined();
    idle.unmount();
    await running(4);
    expect(within(entry("laptop")).queryByText("No new sessions")).toBeNull();
    expect(within(entry("laptop")).getByText(/^4 sessions · /)).toBeDefined();
  });
});

describe("the release line", () => {
  it("says every machine is on the same release only when all report the same one", async () => {
    const same = await show(laptopFirst, undefined, [at(ME, 1, { version: "0.9.0" }), at(OTHER, 1, { version: "0.9.0" })]);
    expect(screen.getByText(/^Every machine is on the same release\./)).toBeDefined();
    same.unmount();
    await show(laptopFirst, undefined, [at(ME, 1, { version: "0.9.0" }), at(OTHER, 1, { version: "0.9.1" })]);
    expect(screen.queryByText(/^Every machine is on the same release\./)).toBeNull();
    expect(screen.getByText(/^Machines run different releases\./)).toBeDefined();
  });

  it("does not call it one release while a machine has not reported its own", async () => {
    await show(laptopFirst, undefined, [at(ME, 1), at(OTHER, 1)]);
    expect(screen.getByText("No release is waiting. Some machines have not reported the release they run.")).toBeDefined();
  });
});

describe("Credentials", () => {
  it("leads to the Credentials page and holds no form of its own", async () => {
    await show();
    const section = screen.getByRole("region", { name: "Credentials" });
    expect(within(section).getByText("Enter a token once and choose which machines should store it.")).toBeDefined();
    expect(within(section).getByRole("link", { name: "Manage accounts →" }).getAttribute("href")).toBe("/settings/credentials");
    expect(within(section).queryByRole("button")).toBeNull();
    expect(screen.queryByText("GitHub tokens")).toBeNull();
  });
});

describe("the ways out of the Machines page", () => {
  it("leads to the Machines view and to AI accounts, and offers no Fleet maintenance", async () => {
    await show();
    expect(screen.getByRole("link", { name: "Fleet overview" }).getAttribute("href")).toBe("/machines");
    expect(screen.getAllByRole("link", { name: "AI accounts" })[0].getAttribute("href")).toBe("/settings/accounts");
    expect(screen.queryByText(/Fleet maintenance/)).toBeNull();
  });
});

describe("a machine's AI providers in its row", () => {
  const counts = (machine: string) => [...new Set(within(entry(machine)).getAllByText(/^\d \/ \d$/).map((e) => e.textContent?.match(/^\d \/ \d/)?.[0]))];

  it("counts the ones signed in there out of all it can hold", async () => {
    const accounts = [{ id: "a1", owner: ME, provider: "claude", identity: "org/ann@acme.dev", email: "ann@acme.dev", directory: "/h/a1", status: "ready" } as const];
    await renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: laptopFirst, accounts }, machines: fleet(records, laptopFirst), here: ME })} />);
    expect(counts("studio")).toEqual(["1 / 4"]);
    expect(counts("laptop")).toEqual(["0 / 4"]);
  });
});

describe("the Machines page on a phone", () => {
  const phone = () => vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, media: query, addEventListener: () => {}, removeEventListener: () => {} }));
  const given = () => settings({ ...laptopFirst, fleet_limits: { max_sessions: 2, max_load_per_core: 2, min_free_disk: 50e9 }, limits: { [OTHER]: { max_sessions: 3, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 } } });
  const on = (wanted: SharedSettings, path?: string) =>
    renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: wanted, records, protocol: FLEET_LIMITS_SINCE }, machines: fleet(records, wanted, {}, [ME, OTHER]), here: ME })} />, path);

  it("sums up the fleet, then the fleet's limits, the order and the ways on, as its frame does", async () => {
    phone();
    await on(given());
    const summary = screen.getByRole("group", { name: "Fleet summary" });
    expect(within(summary).getByText("2 machines · 2 online for work")).toBeDefined();
    expect(within(summary).getByText("laptop coordinates")).toBeDefined();
    const titles = screen.getAllByRole("heading").map((h) => h.textContent);
    expect(titles.slice(0, 4)).toEqual(["Machines", "All machines", "Coordinator order", "Manage fleet"]);
    const manage = screen.getByRole("list", { name: "Manage fleet" });
    expect(within(manage).getAllByRole("link").map((a) => a.getAttribute("href"))).toEqual(["/settings/accounts", "/settings/integrations/vims", "/machines"]);
    expect(screen.queryByText(/Fleet maintenance/)).toBeNull();
  });

  it("opens a fleet limit's stepper under its row and saves what it is set to", async () => {
    phone();
    const calls = mockFetch(new Response(null, { status: 204 }));
    await on(given());
    expect(screen.queryByRole("spinbutton")).toBeNull();
    const row = screen.getByRole("button", { name: "Max sessions 2" });
    expect(row.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(row);
    fireEvent.change(screen.getByRole("spinbutton", { name: "Max sessions for all machines" }), { target: { value: "4" } });
    expect(screen.getByRole("button", { name: "Max sessions 4" }).getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(within(screen.getByRole("region", { name: "Unsaved changes" })).getByRole("button", { name: /^Save/ }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]?.body).toMatchObject({ max_sessions: 4 });
  });

  it("opens the limit a link names", async () => {
    phone();
    await on(given(), "/settings/machines#max_sessions");
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("spinbutton", { name: "Max sessions for all machines" })));
  });

  it("gives each machine its place, its sessions and its overrides, and still moves it", async () => {
    phone();
    const calls = mockFetch(new Response(null, { status: 204 }));
    await on(given());
    expect(names()).toEqual(["laptop", "studio"]);
    expect(grip("laptop").textContent).toBe("01");
    expect(within(entry("laptop")).getByRole("link", { name: "laptop" }).getAttribute("href")).toBe(`/settings/machines/${OTHER}`);
    expect(within(entry("laptop")).getByText("Coordinator · 1 override")).toBeDefined();
    expect(within(entry("laptop")).getByText("Max sessions: 3")).toBeDefined();
    expect(within(entry("studio")).getByText(/^\d\.\d\d load · 0 providers$/)).toBeDefined();
    expect(within(entry("studio")).getByText("Max sessions: fleet default")).toBeDefined();
    press("laptop", "down");
    await waitFor(() => expect(calls).toEqual([{ url: "/api/machines/priority", method: "POST", body: { order: [ME, OTHER] } }]));
  });

  it("says a machine is paused or over its limit in its own row", async () => {
    phone();
    const wanted = settings({ ...laptopFirst, fleet_limits: { max_sessions: 2, max_load_per_core: 0.01, min_free_disk: 0 }, limits: { [OTHER]: { max_sessions: 0, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 } } });
    const busy = records.map((r) => (r.owner === ME ? r : ({ ...r, body: { ...(r as AnyRecord & { kind: "machine_sample" }).body, sessions: 0 } } as AnyRecord)));
    await renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: wanted, records: busy }, machines: fleet(busy, wanted, {}, [ME, OTHER]), here: ME })} />);
    expect(within(entry("laptop")).getByText("Paused")).toBeDefined();
    expect(within(entry("laptop")).getByText(/^Coordinator · No new sessions/)).toBeDefined();
    expect(within(entry("studio")).getByText(/\d load/).className).toContain("--set-err");
  });

  it("says a machine is offline in its own row", async () => {
    phone();
    await renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: laptopFirst }, machines: fleet(records, laptopFirst, {}, [ME]), here: ME })} />);
    expect(within(entry("laptop")).getByText(/^Offline · /)).toBeDefined();
    expect(within(screen.getByRole("group", { name: "Fleet summary" })).getByText("2 machines · 1 online for work")).toBeDefined();
  });

  const reported = (owner: string, body: Partial<MachineSample>): AnyRecord => {
    const r = sample(owner, 1) as AnyRecord & { kind: "machine_sample" };
    return { ...r, body: { ...r.body, ...body } };
  };

  it("does not count a machine it cannot place as online for work", async () => {
    phone();
    const machines = fleet(records, laptopFirst, {}, [ME, OTHER]).map((m) => (m.id === ME ? { ...m, status: "unknown" as const } : m));
    await renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: laptopFirst }, machines, here: ME })} />);
    const summary = screen.getByRole("group", { name: "Fleet summary" });
    expect(within(summary).getByText("2 machines · 1 online for work")).toBeDefined();
    const bars = Array.from(summary.querySelectorAll("[aria-hidden] > span"), (bar) => bar.className);
    expect(bars.filter((tone) => tone.includes("--set-dim"))).toHaveLength(1);
    expect(bars.filter((tone) => tone.includes("--set-ok"))).toHaveLength(0);
    expect(within(entry("studio")).getByText(/^Unknown · /)).toBeDefined();
  });

  it("still says how many sessions run on a machine that is paused", async () => {
    phone();
    const wanted = settings({ ...laptopFirst, limits: { [ME]: { max_sessions: 0, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 } } });
    const busy = [reported(ME, { sessions: 3 }), reported(OTHER, {})];
    await renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: wanted, records: busy }, machines: fleet(busy, wanted, {}, [ME, OTHER]), here: ME })} />);
    expect(within(entry("studio")).getByText("Paused")).toBeDefined();
    expect(within(entry("studio")).getByText(/^3 sessions · /)).toBeDefined();
  });

  it("says a machine is low on disk, has compiles waiting or has not reported yet", async () => {
    phone();
    const wanted = settings({ ...laptopFirst, fleet_limits: { max_sessions: 2, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 50e9 } });
    const low = [reported(ME, { free_disk: 10e9, compiles_waiting: 2 })];
    await renderApp(<SettingsMachines {...pageProps({ state: { ...emptyState, synced: true, settings: wanted, records: low }, machines: fleet(low, wanted, {}, [ME, OTHER]), here: ME })} />);
    const facts = within(entry("studio")).getByText(/10 GB free/);
    expect(facts.textContent).toContain("2 compiles wait for memory");
    expect(facts.className).toContain("--set-err");
    expect(within(entry("laptop")).getByText(/Not reported yet/).className).not.toContain("--set-err");
  });

  it("keeps Add machine, the release line and Credentials", async () => {
    phone();
    await on(given());
    expect(screen.getByRole("button", { name: "Add machine" })).toBeDefined();
    expect(screen.getByRole("region", { name: "Release" })).toBeDefined();
    expect(screen.getByRole("region", { name: "Credentials" })).toBeDefined();
    expect(screen.getByText(/Set max sessions to 0 to pause new work\./)).toBeDefined();
  });
});
