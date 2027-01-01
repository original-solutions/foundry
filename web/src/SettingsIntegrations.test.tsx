import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FactoryStatus, LiveRun, ManualWorkspace, RunHost, VimsHost } from "./api";
import { emptyState, type FleetState, type MachineView } from "./fleet";
import { MIN_PROTOCOL } from "./generated/limits";
import { refusalKey, SettingsIntegrations } from "./SettingsIntegrations";
import { factoryStatus, liveRun, settings } from "./test-fixtures";
import { json, mockFetch, pageProps, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const vims = (over: Partial<VimsHost> = {}): VimsHost => ({ kind: "vims", login: "tomkaczocha", vcpu_limit: 8, ...over });

let setHost: (host: VimsHost | undefined) => void = () => {};
function Harness({ start, integration }: { start?: VimsHost; integration: string }) {
  const [host, set] = useState(start);
  useEffect(() => {
    setHost = set;
  }, []);
  const state = { ...emptyState, synced: true, settings: settings({ ...(host && { host: { vims: host } }) }) };
  return <SettingsIntegrations {...pageProps({ state })} integration={integration} />;
}
const landOn = (hash: string) => renderApp(<SettingsIntegrations {...pageProps()} integration="vims" />, `/settings/integrations/vims#${hash}`);

const show = (start?: VimsHost, integration = "vims") => renderApp(<Harness start={start} integration={integration} />);
const incoming = (host: VimsHost | undefined) => act(() => setHost(host));

const bar = () => screen.queryByRole("region", { name: "Unsaved changes" });
const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const row = (label: string) => screen.getAllByLabelText(label).find((el) => el.closest("[data-row]"))!.closest("[data-row]") as HTMLElement;
const save = () => fireEvent.click(screen.getByRole("button", { name: /^Save/ }));

describe("SettingsIntegrations", () => {
  it("says so for an integration that is not listed, with the way back", async () => {
    await show(undefined, "nope");
    expect(screen.getByText("No integration nope")).toBeDefined();
    expect(screen.getByRole("link", { name: "Settings → Vims" }).getAttribute("href")).toBe("/settings/integrations/vims");
  });

  describe("the Vims page", () => {
    it("shows the defaults while host:vims is unset, and no bar", async () => {
      await show();
      expect(screen.queryByLabelText("Owners")).toBeNull();
      expect((screen.getByLabelText("Login") as HTMLInputElement).value).toBe("");
      expect((screen.getByLabelText("vCPU limit") as HTMLInputElement).value).toBe("8");
      expect(bar()).toBeNull();
    });

    it.each([
      ["Login", "Vims account for new runs", "The one GitHub login Vims runs act as."],
      ["vCPU limit", "Maximum pool size", "Vims's account quota"],
      ["Relay", "Route through the relay.", "Marks new claims on Vims as relay runs"],
    ])("describes %s to a screen reader with its short help and its full one", async (label, short, full) => {
      await show();
      const told = screen.getByLabelText(label).getAttribute("aria-describedby")!.split(" ").map((id) => document.getElementById(id)!.textContent).join(" ");
      expect(told).toContain(short);
      expect(told).toContain(full);
    });

    it("collects edits in the review bar, each as old → new, and a value put back leaves it", async () => {
      await show(vims({ login: "bot" }));
      type("Login", " bot ");
      expect(bar()).toBeNull();
      type("Login", "other");
      type("vCPU limit", "12");
      const region = bar()!;
      expect(region.textContent).toContain("2 changes");
      expect(within(region).getByLabelText("Vims login").textContent).toContain("bot → other");
      expect(within(region).getByLabelText("Vims vCPU limit").textContent).toContain("8 → 12");
      type("vCPU limit", "8");
      expect(bar()!.textContent).toContain("1 change");
    });

    it("counts a vCPU limit typed as another form of the saved number as no change, and a login of digits typed another way as one", async () => {
      await show(vims({ login: "1" }));
      expect(screen.getByRole("spinbutton", { name: "vCPU limit" })).toBeDefined();
      type("vCPU limit", "08");
      expect(bar()).toBeNull();
      type("Login", "01");
      expect(within(bar()!).getByLabelText("Vims login").textContent).toContain("1 → 01");
    });

    it("sends the whole of host:vims, the login trimmed", async () => {
      const calls = mockFetch(json(200, { settings: vims({ login: "bot", vcpu_limit: 4 }) }));
      await show();
      type("Login", " bot ");
      type("vCPU limit", "4");
      save();
      await waitFor(() => expect(bar()).toBeNull());
      expect(calls).toEqual([{ url: "/api/factory/hosts/vims", method: "POST", body: { login: "bot", vcpu_limit: 4, relay: false } }]);
    });

    it("sends the unedited fields too", async () => {
      const calls = mockFetch(json(200, { settings: vims({ vcpu_limit: 16 }) }));
      await show(vims());
      type("vCPU limit", "16");
      save();
      await waitFor(() => expect(calls).toHaveLength(1));
      expect(calls[0].body).toEqual({ login: "tomkaczocha", vcpu_limit: 16, relay: false });
    });

    it("sends nothing for a vCPU limit that is not a whole number", async () => {
      const calls = mockFetch();
      await show();
      type("vCPU limit", "many");
      save();
      expect(await screen.findByText(/vCPU limit must be a whole number, 1 or more/)).toBeDefined();
      expect(calls).toHaveLength(0);
    });

    it.each(["0", "-1", "1.5", "5000000000"])("sends nothing for a vCPU limit of %s, and says so on the vCPU row", async (text) => {
      const calls = mockFetch();
      await show();
      type("vCPU limit", text);
      save();
      expect(await within(row("vCPU limit")).findByText(/must be a whole number, 1 or more/)).toBeDefined();
      expect(calls).toHaveLength(0);
    });

    it("names the largest vCPU limit it takes when a whole number is over it", async () => {
      mockFetch();
      await show();
      type("vCPU limit", "99999999999");
      save();
      expect(await within(row("vCPU limit")).findByText("The vCPU limit must be a whole number, 1 or more, and at most 4,294,967,295")).toBeDefined();
    });

    it("says on each machine whether it holds a Vims token, linking to the Vims token field on the machine's page", async () => {
      const machines = [
        { id: "m1", name: "studio", listed: true, status: "online" as const, sample: null, workspaces: [] },
        { id: "m2", name: "laptop", listed: true, status: "online" as const, sample: null, workspaces: [] },
        { id: "m3", name: "attic", listed: true, status: "offline" as const, sample: null, workspaces: [] },
      ];
      const held = (vims: boolean) => ({ logins: [], skill: true, default: null, gateway: null, vims });
      const state = { ...emptyState, synced: true, settings: settings({ host: { vims: vims() } }), held: { m1: held(true), m2: held(false) } };
      await renderApp(<SettingsIntegrations {...pageProps({ state, machines })} integration="vims" />);
      const tokens = screen.getByRole("list", { name: "Vims token on each machine" });
      expect(within(tokens).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["studioToken setManage →", "laptopNo token storedSet token →", "atticunknownManage →"]);
      expect(within(tokens).getByRole("link", { name: "Manage token on studio" }).getAttribute("href")).toBe("/settings/machines/m1#vims");
      expect(within(tokens).getByRole("link", { name: "Set token on laptop" }).getAttribute("href")).toBe("/settings/machines/m2#vims");
      expect(within(tokens).getByRole("link", { name: "Manage token on attic" }).getAttribute("href")).toBe("/settings/machines/m3#vims");
    });

    it("places a refusal by the key the daemon sends and never by its words", () => {
      expect(refusalKey("owners")).toBeUndefined();
      expect(refusalKey("login")).toBe("login");
      expect(refusalKey("vcpu_limit")).toBe("vcpu_limit");
      expect(refusalKey(undefined)).toBeUndefined();
      expect(refusalKey("kind")).toBeUndefined();
      expect(refusalKey("the body must be exactly a JSON object of login and vcpu_limit, each of the type it has")).toBeUndefined();
    });

    it("sends a vCPU limit of 1", async () => {
      const calls = mockFetch(json(200, { settings: vims({ vcpu_limit: 1 }) }));
      await show();
      type("vCPU limit", "1");
      save();
      await waitFor(() => expect(calls).toHaveLength(1));
      expect(calls[0].body).toMatchObject({ vcpu_limit: 1 });
    });

    const topAlert = () => screen.queryAllByRole("alert").find((a) => !a.closest("[data-row]") && !bar()?.contains(a));

    it.each([
      ["login", 422, "Login", "words that do not name the field"],
      ["vcpu_limit", 422, "vCPU limit", "words that do not name the field"],
    ])("shows a refusal that names %s beside that row, whatever its words", async (field, status, label, error) => {
      mockFetch(json(status, { error, field }));
      await show();
      type("Login", "other");
      save();
      await waitFor(() => expect(within(row(label)).getByText(error)).toBeDefined());
      for (const other of ["Login", "vCPU limit"].filter((l) => l !== label)) expect(within(row(other)).queryByRole("alert")).toBeNull();
      expect(topAlert()).toBeUndefined();
      expect(bar()).not.toBeNull();
    });

    it("shows a refusal that names no field at the top of the form, as a coordinator on protocol 9 or older answers, though its words name one", async () => {
      mockFetch(json(409, { error: "cannot turn relay on while machine m speaks protocol 9, below 11" }));
      await show();
      type("Login", "Other");
      save();
      await waitFor(() => expect(topAlert()).toBeDefined());
      expect(topAlert()!.textContent).toContain("cannot turn relay on");
      for (const label of ["Login", "vCPU limit"]) expect(within(row(label)).queryByRole("alert")).toBeNull();
      expect(bar()).not.toBeNull();
      type("Login", "Other2");
      expect(topAlert()).toBeUndefined();
    });

    it("shows a refusal that names a key this page has no row for at the top of the form", async () => {
      mockFetch(json(422, { error: "the kind is not a host kind this build knows", field: "kind" }));
      await show();
      type("Login", "Other");
      save();
      await waitFor(() => expect(topAlert()).toBeDefined());
    });

    it("marks an edited field that changed elsewhere, and asks for a look before it saves", async () => {
      const calls = mockFetch(json(200, { settings: vims({ vcpu_limit: 12, login: "other" }) }));
      await show();
      type("vCPU limit", "12");
      await incoming(vims({ vcpu_limit: 10 }));
      expect(row("vCPU limit").getAttribute("data-moved")).toBe("true");
      expect(row("vCPU limit").textContent).toContain("This changed elsewhere, to 10, since you edited it.");
      expect((screen.getByLabelText("vCPU limit") as HTMLInputElement).value).toBe("12");
      fireEvent.click(screen.getByRole("button", { name: "Look again" }));
      expect(calls).toHaveLength(0);
      expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
    });

    describe("relay", () => {
      const relay = () => screen.getByLabelText("Relay") as HTMLInputElement;
      const word = () => within(row("Relay")).getByText(/^(On|Off)$/).textContent;

      it("shows relay off while host:vims leaves it out, and on when it is on", async () => {
        await show(vims());
        expect(screen.getByRole("switch", { name: "Relay" })).toBe(relay());
        expect(relay().checked).toBe(false);
        expect(word()).toBe("Off");
        await incoming(vims({ relay: true }));
        expect(relay().checked).toBe(true);
        expect(word()).toBe("On");
      });

      it("turns relay on and off with Enter, and the word beside it follows a click or a key", async () => {
        await show(vims());
        fireEvent.click(relay());
        expect(word()).toBe("On");
        fireEvent.keyDown(relay(), { key: "Enter" });
        expect(relay().checked).toBe(false);
        expect(word()).toBe("Off");
        expect(bar()).toBeNull();
        fireEvent.keyDown(relay(), { key: "Enter" });
        expect(word()).toBe("On");
        expect(bar()!.textContent).toContain("1 change");
      });

      it("collects turning relay on in the review bar as off → on, and sends it with the rest", async () => {
        const calls = mockFetch(json(200, { settings: vims({ relay: true }) }));
        await show(vims());
        fireEvent.click(relay());
        expect(within(bar()!).getByLabelText("Vims relay").textContent).toContain("off → on");
        save();
        await waitFor(() => expect(bar()).toBeNull());
        expect(calls[0].body).toEqual({ login: "tomkaczocha", vcpu_limit: 8, relay: true });
        expect(relay().checked).toBe(true);
      });

      it("sends relay off when it is turned off", async () => {
        const calls = mockFetch(json(200, { settings: vims() }));
        await show(vims({ relay: true }));
        fireEvent.click(relay());
        save();
        await waitFor(() => expect(calls).toHaveLength(1));
        expect(calls[0].body).toMatchObject({ relay: false });
      });

      it("shows a refusal that names relay beside the Relay row", async () => {
        const error = "cannot turn relay on while machine m1 speaks protocol 14, below 15";
        mockFetch(json(409, { error, field: "relay" }));
        await show(vims());
        fireEvent.click(relay());
        save();
        await waitFor(() => expect(within(row("Relay")).getByText(error)).toBeDefined());
        expect(refusalKey("relay")).toBe("relay");
      });
    });

    it("lets a field not being edited follow an incoming change", async () => {
      await show();
      type("vCPU limit", "12");
      await incoming(vims({ login: "other" }));
      expect((screen.getByLabelText("Login") as HTMLInputElement).value).toBe("other");
      expect(row("Login").getAttribute("data-moved")).toBeNull();
      expect((screen.getByLabelText("vCPU limit") as HTMLInputElement).value).toBe("12");
    });
  });
});

describe("SettingsIntegrations setting access", () => {
  const PEER = "machine-2";
  const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
  const reason = `A host setting can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`;

  async function behind(coordinator: number) {
    const calls = mockFetch();
    const state = { ...emptyState, synced: true, settings: settings({ host: { vims: vims() } }), protocol: 33, protocols: { [PEER]: coordinator } };
    await renderApp(<SettingsIntegrations {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} integration="vims" />);
    return calls;
  }

  it("disables each Vims field, says why on its row, and an edit keeps no draft and sends nothing", async () => {
    const calls = await behind(MIN_PROTOCOL - 1);
    const login = screen.getByLabelText("Login") as HTMLInputElement;
    expect(login.disabled).toBe(true);
    expect((screen.getByLabelText("vCPU limit") as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByLabelText("Relay") as HTMLInputElement).disabled).toBe(true);
    expect(within(row("Login")).getByText(reason)).toBeDefined();
    expect(within(row("Relay")).getByText(reason)).toBeDefined();
    type("Login", "other");
    expect(bar()).toBeNull();
    expect(calls).toEqual([]);
  });

  it("refuses Save of a draft made before the acting coordinator turned too old, and sends nothing", async () => {
    const calls = mockFetch();
    let lower: () => void = () => {};
    function Shifting() {
      const [coordinator, setCoordinator] = useState(MIN_PROTOCOL);
      useEffect(() => {
        lower = () => setCoordinator(MIN_PROTOCOL - 1);
      }, []);
      const state = { ...emptyState, synced: true, settings: settings({ host: { vims: vims() } }), protocol: 33, protocols: { [PEER]: coordinator } };
      return <SettingsIntegrations {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} integration="vims" />;
    }
    await renderApp(<Shifting />);
    type("vCPU limit", "12");
    expect(bar()).not.toBeNull();
    act(() => lower());
    expect((screen.getByLabelText("vCPU limit") as HTMLInputElement).disabled).toBe(true);
    save();
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(calls.filter((c) => c.method !== "GET")).toEqual([]);
    expect(screen.getAllByRole("alert").some((a) => a.textContent === reason)).toBe(true);
  });

  it("leaves the Vims fields editable when the acting coordinator speaks the host protocol", async () => {
    await behind(MIN_PROTOCOL);
    expect((screen.getByLabelText("Login") as HTMLInputElement).disabled).toBe(false);
    expect(screen.queryByText(reason)).toBeNull();
  });
});

describe("a link that names a Vims field", () => {
  it("lands on that field", async () => {
    await landOn("relay");
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("Relay")));
  });
});

describe("Pool capacity on the Vims page", () => {
  type OnHost = NonNullable<RunHost["workspaces"]>[number];
  const projectHost = { kind: "vims" as const, on: true, paused: false, login: "tomkaczocha", template: "t", gate_template: "g" };
  const onHost = (name: string, over: Partial<OnHost> = {}): OnHost => ({ name, role: "build", vcpu: 2, power: "running", ...over });
  const run = (issue: number, workspaces: OnHost[], unreachable = false): LiveRun =>
    liveRun({ run: `o__demo__${issue}__1`, parts: { owner: "o", repo: "demo", issue, attempt: 1 }, host: { kind: "vims", workspace: workspaces[0]?.name ?? "", unreachable, workspaces } });
  const status = (runs: LiveRun[], over: Partial<FactoryStatus> = {}) => ({ p1: { ...factoryStatus("p1", {}).p1!, runs, ...over } });
  const manual = (name: string, over: Partial<ManualWorkspace> = {}): ManualWorkspace => ({ workspace: name, owner: "m1", name, project: "p1", branch: "main", source: "main", vcpu: 2, power: "running", ...over });
  const left = (over: Partial<OnHost> = {}) => ({ kind: "vims" as const, run: "o__demo__2406__1", name: "b-2406", on_host: onHost("b-2406", over) });
  const two = [run(2406, [onHost("b-2406")]), run(2412, [onHost("b-2412")])];

  const open = (over: Partial<FleetState> = {}, limit = 8, on = true) =>
    renderApp(
      <SettingsIntegrations
        {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ host: { vims: vims({ vcpu_limit: limit }) }, ...(on && { project_host: { p1: projectHost } }) }), ...over } })}
        integration="vims"
      />,
    );
  const card = () => screen.getByRole("region", { name: "Pool capacity" });
  const meter = () => within(card()).getByRole("meter", { name: "vCPU in use" });
  const parts = () => [...card().querySelectorAll<HTMLElement>("[data-part]")].map((part) => part.dataset.part);
  const labels = () => within(within(card()).getByRole("list", { name: "Running on Vims" })).getAllByRole("listitem").map((li) => li.textContent);
  const unknown = (why: string) => {
    expect(within(card()).getByText("vCPU in use not known")).toBeDefined();
    expect(within(card()).getByText(why)).toBeDefined();
    expect(within(card()).queryByRole("meter")).toBeNull();
    expect(within(card()).queryByRole("list", { name: "Running on Vims" })).toBeNull();
    expect(parts()).toEqual([]);
    expect(card().textContent).not.toMatch(/\d+ (of|vCPU)/);
  };

  it("shows the vCPU in use, one part per running workspace with its issue and size, and what is left", async () => {
    await open({ factory: status(two) });
    expect(within(card()).getByText("4 of 8 vCPU in use")).toBeDefined();
    expect(meter().getAttribute("aria-valuenow")).toBe("4");
    expect(meter().getAttribute("aria-valuemax")).toBe("8");
    expect(parts()).toEqual(["#2406", "#2412", "available"]);
    expect(labels()).toEqual(["#2406 · 2 vCPU", "#2412 · 2 vCPU", "Available 4 vCPU"]);
    expect(within(card()).getByText("Two workspaces use 2 vCPU each.")).toBeDefined();
  });

  it("names a workspace with no issue by its own name, and leaves out one that is not running", async () => {
    await open({ factory: status([run(2406, [onHost("b-2406", { vcpu: 4 }), onHost("g-2406", { power: "asleep" })])]), hostWorkspaces: [manual("foundry-manual-ab12"), manual("gone", { removed: true })] });
    expect(labels()).toEqual(["#2406 · 4 vCPU", "foundry-manual-ab12 · 2 vCPU", "Available 2 vCPU"]);
    expect(within(card()).getByText("Two workspaces use 6 vCPU together.")).toBeDefined();
  });

  it.each([true, false])("reads 0 with an empty bar when nothing runs, with a project switched on: %s", async (on) => {
    await open({ factory: status([]) }, 8, on);
    expect(within(card()).getByText("0 of 8 vCPU in use")).toBeDefined();
    expect(meter().getAttribute("aria-valuenow")).toBe("0");
    expect(parts()).toEqual(["available"]);
    expect(within(card()).getByText("No workspace is running.")).toBeDefined();
  });

  it("shows the true number and a full bar when the use is above the limit", async () => {
    await open({ factory: status([run(2406, [onHost("a", { vcpu: 8 })]), run(2412, [onHost("b", { vcpu: 4 })])]) }, 4);
    expect(within(card()).getByText("12 of 4 vCPU in use")).toBeDefined();
    expect(meter().getAttribute("aria-valuenow")).toBe("4");
    expect(meter().getAttribute("aria-valuetext")).toBe("12 of 4 vCPU in use");
    expect(parts()).toEqual(["#2406", "#2412"]);
    expect(labels()).toEqual(["#2406 · 8 vCPU", "#2412 · 4 vCPU"]);
    const widths = within(card()).getAllByRole("listitem").map((li) => Math.round(parseFloat(li.style.flexBasis)));
    expect(widths).toEqual([67, 33]);
  });

  it("counts a workspace still to be removed after its run has ended, with its issue", async () => {
    await open({ factory: status([], { to_remove: [left()] }) });
    expect(within(card()).getByText("2 of 8 vCPU in use")).toBeDefined();
    expect(labels()).toEqual(["#2406 · 2 vCPU", "Available 6 vCPU"]);
  });

  it("says the use is not known when Vims has not said whether a counted workspace is running", async () => {
    await open({ factory: status([], { to_remove: [left({ power: "unknown" })] }) });
    unknown("Vims has not said whether b-2406 is running, so the vCPU in use is not known");
  });

  it("says the use is not known before Foundry has answered, with no project switched on", async () => {
    await open({ factory: undefined }, 8, false);
    unknown("Not heard from Foundry yet, so the vCPU in use is not known");
  });

  describe("for a project that stopped overflowing and still builds", () => {
    const stopped = (over: Partial<FleetState>, factoryOn = true) =>
      open({ ...over, settings: settings({ host: { vims: vims() }, project_host: { p1: { ...projectHost, on: false } }, project_factory: { p1: { on: factoryOn, paused: false, logins: [], priority: "normal" } } }) });

    it.each<[string, FleetState["factory"], string]>([
      ["has not been heard from", {}, "No status yet from demo, so its workspaces are not counted"],
      ["has no lease holder", status(two, { holds: false }), "No lease holder heard from for demo, so its workspaces are not counted"],
      ["has its runs not listed", status([], { runs_unlisted: true }), "Runs not listed yet for demo, so some of its workspaces may not be counted"],
    ])("says the use is not known when it %s", async (_, factory, why) => {
      await stopped({ factory });
      unknown(why);
    });

    it("still counts the runs that finish on Vims", async () => {
      await stopped({ factory: status(two) });
      expect(within(card()).getByText("4 of 8 vCPU in use")).toBeDefined();
    });

    it("does not wait for it once its factory is off too, when no Vims run can be left", async () => {
      await stopped({ factory: {} }, false);
      expect(within(card()).getByText("0 of 8 vCPU in use")).toBeDefined();
    });
  });

  describe("for a project that was removed and left its entries behind", () => {
    it.each([
      ["Vims on", true],
      ["Vims off and its factory on", false],
    ])("does not wait for a status that never comes, with %s", async (_, on) => {
      await open({
        factory: {},
        settings: settings({ projects: [], host: { vims: vims() }, project_host: { p1: { ...projectHost, on } }, project_factory: { p1: { on: true, paused: false, logins: [], priority: "normal" } } }),
      });
      expect(within(card()).getByText("0 of 8 vCPU in use")).toBeDefined();
    });
  });

  it("says the use is not known when a project on Vims has not been heard from", async () => {
    await open({ factory: {} });
    unknown("No status yet from demo, so its workspaces are not counted");
  });

  it("says the use is not known when no lease holder is heard from", async () => {
    await open({ factory: status(two, { holds: false }) });
    unknown("No lease holder heard from for demo, so its workspaces are not counted");
  });

  it("says the use is not known while the runs are not listed", async () => {
    await open({ factory: status([], { runs_unlisted: true }) });
    unknown("Runs not listed yet for demo, so some of its workspaces may not be counted");
  });

  it("says the use is not known when a running workspace's size is not", async () => {
    await open({ factory: status([...two, run(2420, [onHost("b-2420", { vcpu: undefined })])]) });
    unknown("No vCPU known for b-2420, so it is not counted");
  });

  it("says the use is not known when Vims cannot be reached", async () => {
    await open({ factory: status([run(2406, [onHost("b-2406")], true)]) });
    unknown("Vims cannot be reached, so the vCPU in use is not known");
  });

  it("says the use is not known while the workspaces started by hand are not listed", async () => {
    await open({ factory: status(two), hostsWithheld: true });
    unknown("Workspaces started by hand not listed yet, so they are not counted");
  });

  it("shows a saved limit in the card at once, and not one that is only typed", async () => {
    mockFetch(json(200, { settings: vims({ vcpu_limit: 12 }) }));
    await open({ factory: status(two) });
    type("vCPU limit", "12");
    expect(within(card()).getByText("4 of 8 vCPU in use")).toBeDefined();
    save();
    expect(await within(card()).findByText("4 of 12 vCPU in use")).toBeDefined();
  });

  it("opens Settings → Projects from Project overflow", async () => {
    await open();
    expect(screen.getByRole("link", { name: "Project overflow" }).getAttribute("href")).toBe("/settings/projects");
  });
});
