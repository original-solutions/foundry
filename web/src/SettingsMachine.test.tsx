import { Link, useRouterState } from "@tanstack/react-router";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, Capabilities, MachineHeld, MachineSample, SharedSettings } from "./api";
import { emptyState, fleet } from "./fleet";
import { MACHINE_PAUSE_SINCE, NO_MAX_LOAD_PER_CORE } from "./generated/limits";
import { SettingsMachine } from "./SettingsMachine";
import { settingsToFind } from "./settingSpots";
import { forgetCliUpdates } from "./CliUpdates";
import { forgetInstalls, UpdateChecklist } from "./UpdateChecklist";
import { ME, OTHER, sample, settings } from "./test-fixtures";
import { fakeDaemon, json, mockFetch, pageProps, renderApp, resizable } from "./test-utils";
import { TelemetryContext } from "./FleetView";

afterEach(() => {
  vi.unstubAllGlobals();
  forgetInstalls();
  forgetCliUpdates();
});

const limited = settings({
  machines: [
    { id: ME, name: "studio", address: "", key: "" },
    { id: OTHER, name: "laptop", address: "", key: "" },
  ],
  priority: [ME, OTHER],
  limits: { [OTHER]: { max_sessions: 4, max_load_per_core: 1.5, min_free_disk: 20_000_000_000 } },
});

function at(owner: string, version: number, update: Partial<Pick<MachineSample, "version" | "update_ready" | "update_refused">> = {}): AnyRecord {
  const r = sample(owner, version) as AnyRecord & { kind: "machine_sample" };
  return { ...r, body: { ...r.body, ...update } };
}

function show(id: string, extra: { records?: AnyRecord[]; given?: SharedSettings; online?: string[]; here?: string; capabilities?: Record<string, Capabilities>; held?: Record<string, MachineHeld>; path?: string } = {}) {
  const given = extra.given ?? limited;
  const records = extra.records ?? [at(ME, 1), at(OTHER, 1)];
  const machines = fleet(records, given, {}, extra.online ?? [ME, OTHER]);
  const state = { ...emptyState, synced: true, settings: given, records, capabilities: extra.capabilities ?? {}, held: extra.held ?? {} };
  return renderApp(<SettingsMachine {...pageProps({ state, machines, here: extra.here ?? ME })} machineId={id} />, extra.path);
}

const shown = (label: string) => screen.queryAllByLabelText<HTMLInputElement>(label).find((el) => el.tagName === "INPUT");
const field = (label: string) => {
  if (!shown(label)) fireEvent.click(screen.getByRole("button", { name: label === "Name" ? /^Rename / : `Override ${label}` }));
  return shown(label)!;
};
const name = () => shown("Name")?.value ?? screen.getAllByRole("heading", { level: 3 })[0].textContent;
const type = (label: string, value: string) => fireEvent.change(field(label), { target: { value } });
const bar = () => screen.queryByRole("region", { name: "Unsaved changes" });
const row = (label: string) => (label === "Name" ? field(label).closest("header")! : screen.getByRole("group", { name: label }));
const inherits = (label: string) => row(label).textContent?.includes("Inherited") === true && shown(label) === undefined;
const reset = () => screen.getByRole<HTMLButtonElement>("button", { name: "Reset to fleet defaults" });
const PAUSED_AT_0 = "Paused at 0: no new runs, review rounds or rulings start here. Gates still come, unless you turn off Take new work.";
const limitLabels = ["Max sessions", "Max load per core", "Min free disk (GB)"];

describe("SettingsMachine", () => {
  it("shows its sections in order: the machine, the update, what runs there, then what it keeps", async () => {
    await show(OTHER, { records: [at(ME, 1), at(OTHER, 1, { version: "0.9.0", update_ready: "v0.9.1" })] });
    const headings = screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent);
    expect(headings).toEqual(["laptop", "Update", "On this machine", "Kept on this machine"]);
  });

  it("reads the peer's capabilities from the state: its kept section is editable, and its Vims token is locked as older", async () => {
    const held: MachineHeld = { logins: ["octo"], skill: true, default: "octo", gateway: { key: true, management: false }, vims: true, notify_webhook: false };
    await show(OTHER, { capabilities: { [OTHER]: { machine_settings: true, hosts: false } }, held: { [OTHER]: held } });
    expect(screen.getByRole("button", { name: "Replace gateway key" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Replace Vims token" })).toBeNull();
    expect(screen.queryByLabelText("New Vims token")).toBeNull();
    expect(screen.getByText("Changing this from here needs a newer Foundry on laptop.")).toBeTruthy();
  });

  it("fills the name and limits from the settings, the disk in gigabytes, with no review bar until an edit", async () => {
    await show(OTHER);
    expect(name()).toBe("laptop");
    expect(field("Max sessions").value).toBe("4");
    expect(field("Max load per core").value).toBe("1.5");
    expect(field("Min free disk (GB)").value).toBe("20");
    expect(bar()).toBeNull();
  });

  it("joins name and limits in the review bar and saves them with one request each", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }), new Response(null, { status: 204 }));
    await show(OTHER);

    type("Name", "  desk ");
    type("Max sessions", "6");
    type("Min free disk (GB)", "4.35");
    expect(bar()?.textContent).toContain("3 changes");
    expect(bar()?.textContent).toContain("Name laptop → desk");
    expect(bar()?.textContent).toContain("Max sessions 4 → 6");
    fireEvent.click(screen.getByRole("button", { name: "Save 3 changes" }));

    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([
      { url: `/api/machines/${OTHER}/rename`, method: "POST", body: { name: "desk" } },
      { url: `/api/machines/${OTHER}/limits`, method: "POST", body: { max_sessions: 6, max_load_per_core: 1.5, min_free_disk_gb: 4.35 } },
    ]);
    expect(name()).toBe("desk");
  });

  it("sends the stored disk limit exactly when its field is left alone", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(OTHER, { given: { ...limited, limits: { [OTHER]: { max_sessions: 4, max_load_per_core: 1.5, min_free_disk: 4_355_500_000 } } } });
    expect(field("Min free disk (GB)").value).toBe("4.3555");
    type("Max sessions", "5");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls[0].body).toEqual({ max_sessions: 5, max_load_per_core: 1.5, min_free_disk_gb: 4.3555 });
  });

  it("takes 0 sessions, which pauses the machine, and saves it", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(OTHER);

    type("Max sessions", "0");
    expect(bar()?.textContent).toContain("Max sessions 4 → 0");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: `/api/machines/${OTHER}/limits`, method: "POST", body: { max_sessions: 0, max_load_per_core: 1.5, min_free_disk_gb: 20 } }]);
  });

  it("says what each control does in text on the page, tied to that control", async () => {
    await show(OTHER);
    const help = (group: string) => document.getElementById(screen.getByRole("group", { name: group }).getAttribute("aria-describedby")!)!;
    expect(help("Max sessions").textContent).toContain("0 pauses the machine: placement starts no new runs there.");
    expect(help("Max load per core").textContent).toBe("Placement skips it at this load per core or more.");
    expect(help("Min free disk (GB)").textContent).toBe("Placement skips it with less free disk than this.");
    expect(help("New work").textContent).toContain("A paused laptop takes no new factory run");
    expect(row("Max sessions").title).toBe("");
  });

  it("marks an edited limit's row, and marks it stale once the saved value moves under the edit", async () => {
    const change = await live();
    expect(row("Max sessions").hasAttribute("data-changed")).toBe(false);
    type("Max sessions", "6");
    expect([row("Max sessions").hasAttribute("data-changed"), row("Max sessions").hasAttribute("data-moved")]).toEqual([true, false]);
    change({ limits: { [OTHER]: { max_sessions: 9, max_load_per_core: 1.5, min_free_disk: 20_000_000_000 } } });
    expect(row("Max sessions").hasAttribute("data-moved")).toBe(true);
    expect(row("Max load per core").hasAttribute("data-moved")).toBe(false);
  });

  it("shows a sample that came after the page loaded, in the limits and in what runs there", async () => {
    const late = sample(OTHER, 9, { sessions: 4, load: 3 }) as AnyRecord & { kind: "machine_sample" };
    const snapshot = { samples: {}, latest: { [OTHER]: late } };
    const records = [at(ME, 1), at(OTHER, 1)];
    await renderApp(
      <TelemetryContext.Provider value={{ subscribe: () => () => {}, getSnapshot: () => snapshot }}>
        <SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: limited, records }, machines: fleet(records, limited, {}, [ME, OTHER]), here: ME })} machineId={OTHER} />
      </TelemetryContext.Provider>,
    );
    expect(row("Max sessions").textContent).toContain("4 running · full");
    expect(row("Max load per core").textContent).toContain("3.00 load per core now");
    expect(screen.getByRole("region", { name: "On this machine" }).textContent).toContain("4 / 4");
    expect(screen.getAllByRole("listitem", { name: "laptop" })[0].textContent).toContain("4 sessions");
  });

  it("says beside Max sessions that 0 pauses the machine, that gates still come and what stops them", async () => {
    await show(OTHER, { given: { ...limited, limits: { [OTHER]: { max_sessions: 0, max_load_per_core: 1.5, min_free_disk: 20_000_000_000 } } } });
    expect(within(row("Max sessions")).getByText(PAUSED_AT_0)).toBeDefined();
  });

  it("says nothing of a pause for a machine with a session limit above 0", async () => {
    await show(OTHER);
    expect(screen.queryByText("Paused")).toBeNull();
  });

  it("shows a reset as one change to the fleet defaults, and sends it to the clear route", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(OTHER);

    fireEvent.click(reset());
    expect(bar()?.textContent).toContain("1 change");
    expect(bar()?.textContent).toContain("Limits At most 4 sessions · load 1.5 per core · 20 GB disk free → fleet defaults");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: `/api/machines/${OTHER}/limits/clear`, method: "POST", body: undefined }]);
  });

  it("offers no Reset to fleet defaults for a machine with none", async () => {
    await show(ME);
    expect(reset().disabled).toBe(true);
  });

  it("inherits every limit on a machine with none of its own, and says none where the fleet has none", async () => {
    await show(ME);
    for (const label of limitLabels) {
      expect(inherits(label)).toBe(true);
      expect(row(label).textContent).toContain("Fleet default none");
    }
  });

  it("keeps the control of a limit emptied while typing, and inherits all three after a reset", async () => {
    await show(OTHER);
    type("Max load per core", "");
    expect(shown("Max load per core")?.placeholder).toBe("none");
    fireEvent.click(reset());
    for (const label of limitLabels) expect(inherits(label)).toBe(true);
  });

  it("saves Max sessions 0 alone on a machine with no limits, sending the other two blank", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(ME);

    type("Max sessions", "0");
    expect(inherits("Max load per core")).toBe(true);
    expect(inherits("Min free disk (GB)")).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: `/api/machines/${ME}/limits`, method: "POST", body: { max_sessions: 0, max_load_per_core: null, min_free_disk_gb: null } }]);
  });

  it("inherits a limit stored at its no-limit value beside one that is set", async () => {
    await show(OTHER, { given: { ...limited, limits: { [OTHER]: { max_sessions: 0, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 } } } });
    expect(field("Max sessions").value).toBe("0");
    for (const label of ["Max load per core", "Min free disk (GB)"]) expect(inherits(label)).toBe(true);
    expect(screen.getByText(PAUSED_AT_0)).toBeDefined();
    expect(bar()).toBeNull();
  });

  it("inherits a limit once it is saved at its no-limit value", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(OTHER);

    type("Min free disk (GB)", "0");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: `/api/machines/${OTHER}/limits`, method: "POST", body: { max_sessions: 4, max_load_per_core: 1.5, min_free_disk_gb: 0 } }]);
    expect(inherits("Min free disk (GB)")).toBe(true);
    expect(field("Max sessions").value).toBe("4");
  });

  it("shows the daemon's refusal of a lone limit at its no-limit value beside that limit, and keeps the change", async () => {
    mockFetch(json(422, { error: "set at least one limit, or clear the limits" }));
    await show(ME);

    type("Min free disk (GB)", "0");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

    await waitFor(() => expect(row("Min free disk (GB)").textContent).toContain("set at least one limit, or clear the limits"));
    expect(bar()?.textContent).toContain("1 change");
    expect(field("Min free disk (GB)").value).toBe("0");
    expect(reset().disabled).toBe(false);
  });

  it("Discard puts the saved values back", async () => {
    await show(OTHER);
    type("Name", "desk");
    fireEvent.click(reset());
    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    expect(bar()).toBeNull();
    expect(name()).toBe("laptop");
    expect(field("Max sessions").value).toBe("4");
  });

  it("keeps a refused change in the bar with the daemon's reason, and lets the saved one leave", async () => {
    const calls = mockFetch(json(409, { error: 'another machine is named "studio"' }), new Response(null, { status: 204 }));
    await show(OTHER);

    type("Name", "studio");
    type("Max sessions", "6");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));

    await waitFor(() => expect(row("Name").textContent).toContain('another machine is named "studio"'));
    expect(bar()?.textContent).toContain("1 change");
    expect(bar()?.textContent).toContain("Name laptop → studio");
    expect(bar()?.textContent).not.toContain("Max sessions");
    expect(calls).toHaveLength(2);
  });

  it("keeps a refused limits change in the bar with the daemon's reason beside its field", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }), json(503, { error: "the coordinator is not reachable" }));
    await show(OTHER);

    type("Name", "desk");
    type("Max sessions", "6");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));

    await waitFor(() => expect(row("Max sessions").textContent).toContain("the coordinator is not reachable"));
    expect(bar()?.textContent).toContain("Max sessions 4 → 6");
    expect(bar()?.textContent).not.toContain("Name laptop");
    expect(calls).toHaveLength(2);
  });

  it.each([
    ["Max sessions", "-1", "max_sessions", "the maximum sessions is a whole number from 0 to 4294967295", { max_sessions: -1, max_load_per_core: 1.5, min_free_disk_gb: 20 }],
    ["Max sessions", "", "max_sessions", "the maximum sessions is a whole number from 0 to 4294967295", { max_sessions: null, max_load_per_core: 1.5, min_free_disk_gb: 20 }],
    ["Max load per core", "", "max_load_per_core", "the maximum load per core is a number above 0", { max_sessions: 4, max_load_per_core: null, min_free_disk_gb: 20 }],
    ["Max load per core", "0", "max_load_per_core", "the maximum load per core is a number above 0", { max_sessions: 4, max_load_per_core: 0, min_free_disk_gb: 20 }],
    ["Min free disk (GB)", "-1", "min_free_disk_gb", "the minimum free disk is a number of gigabytes, 0 or more", { max_sessions: 4, max_load_per_core: 1.5, min_free_disk_gb: -1 }],
  ])("sends %s %j and places the daemon's refusal naming %s beside that field", async (label, value, key, message, body) => {
    const calls = mockFetch(new Response(null, { status: 204 }), json(422, { error: message, field: key }));
    await show(OTHER);

    type("Name", "desk");
    type(label, value);
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));

    await waitFor(() => expect(row(label).textContent).toContain(message));
    expect(calls).toEqual([
      { url: `/api/machines/${OTHER}/rename`, method: "POST", body: { name: "desk" } },
      { url: `/api/machines/${OTHER}/limits`, method: "POST", body },
    ]);
    expect(bar()?.textContent).toContain(label.replace(" (GB)", ""));
  });

  it("places the daemon's refusal naming another limit beside the field it names", async () => {
    const message = "the minimum free disk is a number of gigabytes, 0 or more";
    mockFetch(json(422, { error: message, field: "min_free_disk_gb" }));
    await show(OTHER);

    type("Max sessions", "6");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

    await waitFor(() => expect(row("Min free disk (GB)").textContent).toContain(message));
    expect(row("Max sessions").textContent).not.toContain(message);
  });

  it.each([
    ["no field", { error: "the limits are not taken" }],
    ["a field the form does not show", { error: "the limits are not taken", field: "colour" }],
  ])("places a limits refusal naming %s beside the limit that changed, and keeps the edit", async (_, answer) => {
    mockFetch(json(422, answer));
    await show(OTHER);

    type("Max load per core", "2");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

    await waitFor(() => expect(row("Max load per core").textContent).toContain("the limits are not taken"));
    expect(row("Max sessions").textContent).not.toContain("the limits are not taken");
    expect(bar()?.textContent).toContain("Max load per core 1.5 → 2");
  });

  it("steps a limit up and down from its value, and takes a fraction the step does not reach", async () => {
    await show(OTHER);
    fireEvent.click(screen.getByRole("button", { name: "Raise Max sessions" }));
    expect(field("Max sessions").value).toBe("5");
    fireEvent.click(screen.getByRole("button", { name: "Lower Max load per core" }));
    expect(field("Max load per core").value).toBe("1.0");
    type("Max load per core", "1.25");
    expect(field("Max load per core").value).toBe("1.25");
  });

  it("counts a name typed with spaces around the one it has as no change", async () => {
    await show(OTHER);
    type("Name", " laptop ");
    expect(bar()).toBeNull();
  });

  it("compares the name as text, so a name of digits typed another way is a change", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    const given = settings({ ...limited, machines: [limited.machines[0], { id: OTHER, name: "1", address: "", key: "" }] });
    await show(OTHER, { given });
    type("Name", "01");
    expect(bar()?.textContent).toContain("Name 1 → 01");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: `/api/machines/${OTHER}/rename`, method: "POST", body: { name: "01" } }]);
  });

  describe("leaving with unsaved edits", () => {
    async function withWayOut() {
      function Path() {
        return <output aria-label="Path">{useRouterState({ select: (s) => s.location.pathname })}</output>;
      }
      const machines = fleet([at(ME, 1), at(OTHER, 1)], limited, {}, [ME, OTHER]);
      await renderApp(
        <>
          <Link to="/settings/machines/$machine" params={{ machine: OTHER }}>
            In
          </Link>
          <Link to="/settings">Away</Link>
          <Path />
          <SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: limited }, machines, here: ME })} machineId={OTHER} />
        </>,
      );
      fireEvent.click(screen.getByRole("link", { name: "In" }));
      await waitFor(() => expect(path()).toBe(`/settings/machines/${OTHER}`));
    }
    const path = () => screen.getByRole("status", { name: "Path" }).textContent;

    it("asks before leaving with an unsaved name, and Cancel stays with the edit", async () => {
      const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
      await withWayOut();
      type("Name", "desk");

      fireEvent.click(screen.getByRole("link", { name: "Away" }));
      await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
      expect(path()).toBe(`/settings/machines/${OTHER}`);
      expect(name()).toBe("desk");

      confirm.mockReturnValue(true);
      fireEvent.click(screen.getByRole("link", { name: "Away" }));
      await waitFor(() => expect(path()).toBe("/settings"));
      confirm.mockRestore();
    });

    it("leaves without asking when nothing is unsaved", async () => {
      const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
      await withWayOut();
      fireEvent.click(screen.getByRole("link", { name: "Away" }));
      await waitFor(() => expect(path()).toBe("/settings"));
      expect(confirm).not.toHaveBeenCalled();
      confirm.mockRestore();
    });
  });

  it("locks the name, limits and a reset, and offers no Remove, for a machine the machine list does not hold", async () => {
    const given = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }], priority: [ME] });
    await show(OTHER, { given });
    expect(screen.getByText(/does not hold this machine yet/)).toBeDefined();
    expect(screen.queryByRole("button", { name: /^Rename/ })).toBeNull();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Override Max sessions" }).disabled).toBe(true);
    expect(reset().disabled).toBe(true);
    expect(screen.queryByRole("button", { name: "Remove from fleet" })).toBeNull();
  });

  it("keeps the shared section editable, and saving, while the machine is offline", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(OTHER, { online: [ME] });

    expect(field("Name").disabled).toBe(false);
    expect(field("Max sessions").disabled).toBe(false);
    type("Name", "desk");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: `/api/machines/${OTHER}/rename`, method: "POST", body: { name: "desk" } }]);
  });

  async function live() {
    let change: (next: SharedSettings) => void = () => {};
    function Live() {
      const [given, setGiven] = useState(limited);
      change = setGiven;
      const machines = fleet([at(ME, 1), at(OTHER, 1)], given, {}, [ME, OTHER]);
      return <SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: given }, machines, here: ME })} machineId={OTHER} />;
    }
    await renderApp(<Live />);
    return (next: Partial<SharedSettings>) => act(() => change({ ...limited, seq: 2, ...next }));
  }
  const renamed = (name: string) => ({ machines: [limited.machines[0], { id: OTHER, name, address: "", key: "" }] });

  it("lets untouched fields follow the settings as they change", async () => {
    const change = await live();
    type("Name", "desk");
    change({ limits: { [OTHER]: { max_sessions: 9, max_load_per_core: 1.5, min_free_disk: 20_000_000_000 } } });
    expect(field("Max sessions").value).toBe("9");
    expect(name()).toBe("desk");
    expect(bar()?.textContent).toContain("1 change");
  });

  it("marks a field being edited that changed elsewhere, and asks for a fresh look before Save", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    const change = await live();
    type("Name", "desk");
    change(renamed("den"));

    expect(bar()?.textContent).toContain("Name den → desk");
    expect(bar()?.textContent).toContain("changed elsewhere");
    fireEvent.click(screen.getByRole("button", { name: "Look again" }));
    expect(calls).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: `/api/machines/${OTHER}/rename`, method: "POST", body: { name: "desk" } }]);
  });

  it("shows a saved name until the settings carry it, then follows them again", async () => {
    mockFetch(new Response(null, { status: 204 }));
    const change = await live();
    type("Name", "desk");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(name()).toBe("desk");
    change(renamed("desk"));
    expect(name()).toBe("desk");
    change({ ...renamed("den"), seq: 3 });
    expect(name()).toBe("den");
    expect(bar()).toBeNull();
  });

  it("keeps a decimal as typed over a saved whole number, and counts it a change only once it differs", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(ME, { given: { ...limited, limits: { [ME]: { max_sessions: 4, max_load_per_core: 1, min_free_disk: 20_000_000_000 } } } });
    type("Max load per core", "1.0");
    expect(field("Max load per core").value).toBe("1.0");
    expect(bar()).toBeNull();
    type("Max load per core", "1.05");
    expect(field("Max load per core").value).toBe("1.05");
    expect(bar()?.textContent).toContain("Max load per core 1 → 1.05");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: `/api/machines/${ME}/limits`, method: "POST", body: { max_sessions: 4, max_load_per_core: 1.05, min_free_disk_gb: 20 } }]);
  });

  it("shows a refused reset on the limit rows when the rename went through", async () => {
    mockFetch(new Response(null, { status: 204 }), json(503, { error: "the coordinator is not reachable" }));
    await show(OTHER);
    type("Name", "desk");
    fireEvent.click(reset());
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(row("Max sessions").textContent).toContain("the coordinator is not reachable"));
    expect(bar()?.textContent).toContain("1 change");
    type("Max sessions", "6");
    expect(row("Max sessions").textContent).not.toContain("the coordinator is not reachable");
    expect(row("Max load per core").textContent).not.toContain("the coordinator is not reachable");
  });

  it("saves a rename and a reset together with one request each", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }), new Response(null, { status: 204 }));
    await show(OTHER);
    type("Name", "desk");
    fireEvent.click(reset());
    expect(bar()?.textContent).toContain("2 changes");
    expect(bar()?.textContent).toContain("Name laptop → desk");
    expect(bar()?.textContent).toMatch(/Limits .* → fleet defaults/);
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([
      { url: `/api/machines/${OTHER}/rename`, method: "POST", body: { name: "desk" } },
      { url: `/api/machines/${OTHER}/limits/clear`, method: "POST", body: undefined },
    ]);
  });

  it("asks for a fresh look, sending nothing, when the limits changed elsewhere under a reset", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    const change = await live();
    fireEvent.click(reset());
    change({ limits: { [OTHER]: { max_sessions: 9, max_load_per_core: 1.5, min_free_disk: 20_000_000_000 } } });
    expect(bar()?.textContent).toContain("changed elsewhere");
    fireEvent.click(screen.getByRole("button", { name: "Look again" }));
    expect(calls).toEqual([]);
  });

  it("keeps typing made while a save is out, and still counts it one change", async () => {
    const out: { url: string; answer: (r: Response) => void }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((url: string) => new Promise<Response>((answer) => out.push({ url, answer }))),
    );
    await show(OTHER);
    type("Name", "desk");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(out).toHaveLength(1));
    type("Name", "desk2");
    await act(async () => out[0].answer(new Response(null, { status: 204 })));
    expect(name()).toBe("desk2");
    expect(bar()?.textContent).toContain("1 change");
    expect(bar()?.textContent).not.toContain("changed elsewhere");
    expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
  });

  function held() {
    const out: { url: string; answer: (r: Response) => void }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((url: string) => new Promise<Response>((answer) => out.push({ url, answer }))),
    );
    return out;
  }

  it("does not mark a field typed into while a save was out as changed elsewhere, whatever was sent", async () => {
    const out = held();
    await show(OTHER);
    type("Name", "desk ");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(out).toHaveLength(1));
    type("Name", "desk2");
    await act(async () => out[0].answer(new Response(null, { status: 204 })));
    expect(bar()?.textContent).not.toContain("changed elsewhere");
    expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
  });

  it("does not mark a limit typed into while another limit's save was out as changed elsewhere", async () => {
    const out = held();
    await show(OTHER);
    type("Max sessions", "5");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(out).toHaveLength(1));
    type("Max load per core", "2");
    await act(async () => out[0].answer(new Response(null, { status: 204 })));
    expect(row("Max load per core").textContent).not.toContain("changed elsewhere");
    expect(bar()?.textContent).not.toContain("changed elsewhere");
    expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
  });

  it("keeps a name typed back to the saved one while its save is out, as a change from what was sent", async () => {
    const out = held();
    await show(OTHER);
    type("Name", "desk");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(out).toHaveLength(1));
    type("Name", "laptop");
    await act(async () => out[0].answer(new Response(null, { status: 204 })));
    expect(name()).toBe("laptop");
    expect(bar()?.textContent).toContain("Name desk → laptop");
  });

  it("keeps a name typed back key by key while its save is out, as a change from what was sent", async () => {
    const out = held();
    await show(OTHER);
    type("Name", "desk");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(out).toHaveLength(1));
    for (const typed of ["des", "de", "", "l", "laptop"]) type("Name", typed);
    await act(async () => out[0].answer(new Response(null, { status: 204 })));
    expect(name()).toBe("laptop");
    expect(bar()?.textContent).toContain("Name desk → laptop");
  });

  it("keeps a limit typed back to the saved one while its save is out, as a change from what was sent", async () => {
    const out = held();
    await show(OTHER);
    type("Max sessions", "5");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(out).toHaveLength(1));
    type("Max sessions", "4");
    await act(async () => out[0].answer(new Response(null, { status: 204 })));
    expect(field("Max sessions").value).toBe("4");
    expect(bar()?.textContent).toContain("Max sessions 5 → 4");
  });

  it("drops a name typed back to the saved one when its save is refused, so the field follows the settings again", async () => {
    const out = held();
    const change = await live();
    type("Name", "desk");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(out).toHaveLength(1));
    type("Name", "laptop");
    await act(async () => out[0].answer(json(409, { error: "a machine is already named desk" })));
    expect(name()).toBe("laptop");
    expect(bar()).toBeNull();
    change(renamed("den"));
    expect(name()).toBe("den");
    expect(bar()).toBeNull();
  });

  const listed = (label: string) => bar()?.querySelector(`li[aria-label="${label}"]`) ?? null;

  it("drops a field typed back to its saved value when its save is refused, and keeps the other edit", async () => {
    const out = held();
    const change = await live();
    type("Name", "desk");
    type("Max sessions", "6");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(out).toHaveLength(2));
    type("Name", "laptop");
    await act(async () => {
      out[0].answer(json(409, { error: "a machine is already named desk" }));
      out[1].answer(json(503, { error: "the coordinator is not reachable" }));
    });
    expect(listed("Name")).toBeNull();
    expect(bar()?.textContent).toContain("Max sessions 4 → 6");

    change(renamed("den"));
    expect(name()).toBe("den");
    expect(listed("Name")).toBeNull();
    expect(bar()?.textContent).toContain("Max sessions 4 → 6");
  });

  it("drops a field typed to the newest saved value when its save is refused, though it was typed before that value arrived", async () => {
    const out = held();
    const change = await live();
    type("Name", "desk");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(out).toHaveLength(1));
    type("Name", "den");
    change(renamed("den"));
    await act(async () => out[0].answer(json(409, { error: "a machine is already named desk" })));

    change({ ...renamed("loft"), seq: 3 });
    expect(name()).toBe("loft");
    expect(bar()).toBeNull();
  });

  it("keeps a field typed back to the value it started from when its save is refused after the settings moved", async () => {
    const out = held();
    const change = await live();
    type("Name", "desk");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(out).toHaveLength(1));
    type("Name", "laptop");
    change(renamed("den"));
    await act(async () => out[0].answer(json(409, { error: "a machine is already named desk" })));

    expect(name()).toBe("laptop");
    expect(bar()?.textContent).toContain("Name den → laptop");
  });

  describe("the update", () => {
    const ready = (id: string) => [at(ME, 1, id === ME ? { version: "0.9.0", update_ready: "v0.9.1" } : {}), at(OTHER, 1, id === OTHER ? { version: "0.9.0", update_ready: "v0.9.1" } : {})];

    function pending() {
      const out: { url: string; answer: (r: Response) => void; drop: (e: Error) => void }[] = [];
      vi.stubGlobal(
        "fetch",
        vi.fn((url: string) => new Promise<Response>((answer, drop) => out.push({ url, answer, drop }))),
      );
      return out;
    }

    async function both(start: string) {
      let open: (id: string) => void = () => {};
      const machines = fleet([at(ME, 1, { version: "0.9.0", update_ready: "v0.9.1" }), at(OTHER, 1, { version: "0.9.0", update_ready: "v0.9.1" })], limited, {}, [ME, OTHER]);
      function Live() {
        const [id, setId] = useState(start);
        open = setId;
        return <SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: limited }, machines, here: ME })} machineId={id} />;
      }
      await renderApp(<Live />);
      return (id: string) => act(() => open(id));
    }

    it("is absent while no release is ready on the machine", async () => {
      await show(OTHER, { records: [at(ME, 1), at(OTHER, 1, { version: "0.9.1" })] });
      expect(screen.queryByRole("heading", { name: "Update" })).toBeNull();
    });

    it("says the tag is ready, and Install sends it and shows Restarting on a 202", async () => {
      const calls = mockFetch(json(202, {}));
      await show(OTHER, { records: ready(OTHER) });

      expect(screen.getByText("v0.9.1 is ready")).toBeDefined();
      fireEvent.click(screen.getByRole("button", { name: "Install" }));

      await screen.findByText(/^Restarting/);
      expect(calls).toEqual([{ url: `/api/machines/${OTHER}/update`, method: "POST", body: { tag: "v0.9.1" } }]);
      expect(screen.queryByRole("button", { name: "Install" })).toBeNull();
    });

    it("shows the checklist's text for a refusal, and Install again", async () => {
      mockFetch(json(503, { error: "laptop is offline" }));
      await show(OTHER, { records: ready(OTHER) });
      fireEvent.click(screen.getByRole("button", { name: "Install" }));
      await screen.findByText("Not sent: laptop is offline");
      expect(screen.getByRole("button", { name: "Install" })).toBeDefined();
    });

    async function sampled(first: AnyRecord[]) {
      let change: (next: AnyRecord[]) => void = () => {};
      function Live() {
        const [records, setRecords] = useState(first);
        change = setRecords;
        const machines = fleet(records, limited, {}, [ME, OTHER]);
        return <SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: limited }, machines, here: ME })} machineId={OTHER} />;
      }
      await renderApp(<Live />);
      return (next: AnyRecord[]) => act(() => change(next));
    }

    it("drops the status of an older tag's install when a newer release is ready", async () => {
      mockFetch(json(202, {}));
      const next = await sampled(ready(OTHER));
      fireEvent.click(screen.getByRole("button", { name: "Install" }));
      await screen.findByText(/^Restarting/);
      next([at(ME, 1), at(OTHER, 2, { version: "0.9.1", update_ready: "v0.9.2" })]);
      expect(screen.getByText("v0.9.2 is ready")).toBeDefined();
      expect(screen.getByRole("button", { name: "Install" })).toBeDefined();
      expect(screen.queryByText(/^(Restarting|Running)/)).toBeNull();
    });

    it("goes once the machine's release is no longer ready", async () => {
      mockFetch(json(202, {}));
      const next = await sampled(ready(OTHER));
      fireEvent.click(screen.getByRole("button", { name: "Install" }));
      await screen.findByText(/^Restarting/);
      next([at(ME, 1), at(OTHER, 2, { version: "0.9.1" })]);
      expect(screen.queryByRole("heading", { name: "Update" })).toBeNull();
    });

    it("offers no Install while the page does not know which machine serves it", async () => {
      const calls = mockFetch(json(202, {}));
      const machines = fleet(ready(OTHER), limited, {}, [ME, OTHER]);
      await renderApp(<SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: limited }, machines, here: undefined })} machineId={OTHER} />);
      expect(screen.getByText("v0.9.1 is ready")).toBeDefined();
      const install = screen.queryByRole<HTMLButtonElement>("button", { name: "Install" });
      if (install) fireEvent.click(install);
      expect(install === null || install.disabled).toBe(true);
      expect(calls).toEqual([]);
    });

    it("says, before anything is sent, that the machine serving the page restarts", async () => {
      const calls = mockFetch();
      await show(ME, { records: ready(ME) });
      const update = screen.getByRole("region", { name: "Update" });
      expect(within(update).getByText(/this machine serves this page: it restarts/i)).toBeDefined();
      expect(calls).toEqual([]);
    });

    it("says nothing of a restart on another machine's page", async () => {
      await show(OTHER, { records: ready(OTHER) });
      expect(within(screen.getByRole("region", { name: "Update" })).queryByText(/serves this page/i)).toBeNull();
    });

    for (const [how, end] of [
      ["drops", (c: { answer: (r: Response) => void; drop: (e: Error) => void }) => c.drop(new TypeError("Failed to fetch"))],
      ["answers 504", (c: { answer: (r: Response) => void; drop: (e: Error) => void }) => c.answer(json(504, { error: "the link went down" }))],
    ] as const) {
      it(`offers no Install again on the serving machine when its call ${how}, since it may be restarting`, async () => {
        const out = pending();
        await show(ME, { records: ready(ME) });
        fireEvent.click(screen.getByRole("button", { name: "Install" }));
        await waitFor(() => expect(out).toHaveLength(1));
        await act(async () => end(out[0]));
        expect(await screen.findByText(/^Sent, outcome unknown/)).toBeDefined();
        expect(screen.queryByRole("button", { name: "Install" })).toBeNull();
        expect(screen.getByText(/the machine serving this page may be restarting/i)).toBeDefined();
      });

      it(`offers Install again on another machine when its call ${how}`, async () => {
        const out = pending();
        await show(OTHER, { records: ready(OTHER) });
        fireEvent.click(screen.getByRole("button", { name: "Install" }));
        await act(async () => end(out[0]));
        expect(await screen.findByText(/^Sent, outcome unknown/)).toBeDefined();
        expect(screen.getByRole("button", { name: "Install" })).toBeDefined();
      });
    }

    it("shows another machine's page with none of the last machine's install", async () => {
      mockFetch(json(202, {}));
      const open = await both(OTHER);
      fireEvent.click(screen.getByRole("button", { name: "Install" }));
      await screen.findByText(/^Restarting/);
      open(ME);
      expect(screen.queryByText(/^Restarting/)).toBeNull();
    });

    it("opens another machine's page with none of the last machine's unsaved edits", async () => {
      const open = await both(OTHER);
      type("Name", "desk");
      open(ME);
      expect(name()).toBe("studio");
      expect(bar()).toBeNull();
    });

    it("names the machine serving the page, not this one, when another machine's page is held by its restart", async () => {
      mockFetch(json(202, {}));
      const open = await both(ME);
      fireEvent.click(screen.getByRole("button", { name: "Install" }));
      await screen.findByText(/^Restarting/);
      open(OTHER);
      expect(screen.getByText(/the machine serving this page is restarting/i)).toBeDefined();
      expect(screen.queryByText(/^this machine is restarting/i)).toBeNull();
      expect(screen.queryByRole("button", { name: "Install" })).toBeNull();
    });

    async function pageAndChecklist() {
      const machines = fleet([at(ME, 1, { version: "0.9.0", update_ready: "v0.9.1" }), at(OTHER, 1, { version: "0.9.0", update_ready: "v0.9.1" })], limited, {}, [ME, OTHER]);
      await renderApp(
        <>
          <SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: limited }, machines, here: ME })} machineId={OTHER} />
          <UpdateChecklist machines={machines} here={ME} />
        </>,
      );
      return within(screen.getByRole("region", { name: "Install the waiting release" }));
    }

    it("holds the checklist, and keeps its picks, while an Install from a machine's page is out", async () => {
      const out = pending();
      const checklist = await pageAndChecklist();
      fireEvent.click(within(screen.getByRole("region", { name: "Update" })).getByRole("button", { name: "Install" }));

      expect(checklist.getByRole("list", { name: "Machines with a release waiting" })).toBeDefined();
      expect(checklist.queryByRole("list", { name: "Installs" })).toBeNull();
      expect(checklist.getByText(/still out/i)).toBeDefined();
      expect(checklist.getByRole<HTMLButtonElement>("button", { name: "Install" }).disabled).toBe(true);
      await act(async () => out[0].answer(json(202, {})));
      expect(checklist.getByRole<HTMLButtonElement>("button", { name: "Install" }).disabled).toBe(false);
    });

    it("shows on a machine's page what became of the install the checklist sent it", async () => {
      mockFetch(json(202, {}));
      const checklist = await pageAndChecklist();
      fireEvent.click(checklist.getByRole("checkbox", { name: "studio v0.9.1" }));
      fireEvent.click(checklist.getByRole("button", { name: "Install" }));

      const page = within(screen.getByRole("region", { name: "Update" }));
      expect(await page.findByText(/^Restarting/)).toBeDefined();
      expect(page.queryByRole("button", { name: "Install" })).toBeNull();
    });

    it("offers no Install on the serving machine's page while an install to another machine is still out", async () => {
      const out = pending();
      const open = await both(OTHER);
      fireEvent.click(screen.getByRole("button", { name: "Install" }));
      open(ME);
      expect(screen.queryByRole("button", { name: "Install" })).toBeNull();
      expect(screen.getByText(/still out/i)).toBeDefined();
      await act(async () => out[0].answer(json(202, {})));
      expect(await screen.findByRole("button", { name: "Install" })).toBeDefined();
    });
  });

  describe("removing", () => {
    it("is absent on the machine serving the page", async () => {
      await show(ME);
      expect(screen.queryByRole("button", { name: "Remove from fleet" })).toBeNull();
      expect(screen.queryByRole("heading", { name: "Remove from the fleet" })).toBeNull();
    });

    it("is absent while the page does not know which machine serves it", async () => {
      const machines = fleet([at(ME, 1), at(OTHER, 1)], limited, {}, [ME, OTHER]);
      await renderApp(<SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: limited }, machines, here: undefined })} machineId={OTHER} />);
      expect(screen.queryByRole("button", { name: "Remove from fleet" })).toBeNull();
    });

    it("says beside its button what removing does to the sessions already running there", async () => {
      await show(OTHER);
      const button = screen.getByRole("button", { name: "Remove from fleet" });
      expect(document.getElementById(button.getAttribute("aria-describedby")!)?.textContent).toBe("Sessions already running here carry on, outside the fleet.");
    });

    it("asks once more, with the name, and posts nothing until confirmed", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show(OTHER);

      fireEvent.click(screen.getByRole("button", { name: "Remove from fleet" }));
      const dialog = screen.getByRole("dialog", { name: "Remove laptop" });
      expect(dialog.textContent).toContain("will be cut off from every machine");
      expect(dialog.textContent).toContain("Sessions already running here carry on, outside the fleet.");
      expect(calls).toEqual([]);
      fireEvent.click(within(dialog).getByRole("button", { name: "Remove from fleet" }));

      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(calls).toEqual([{ url: `/api/machines/${OTHER}/remove`, method: "POST", body: undefined }]);
    });

    it("shows a refusal in the dialog and keeps it open", async () => {
      mockFetch(json(409, { error: "laptop is the acting coordinator" }));
      await show(OTHER);
      fireEvent.click(screen.getByRole("button", { name: "Remove from fleet" }));
      const dialog = screen.getByRole("dialog", { name: "Remove laptop" });
      fireEvent.click(within(dialog).getByRole("button", { name: "Remove from fleet" }));
      expect((await within(dialog).findByRole("alert")).textContent).toBe("laptop is the acting coordinator");
    });
  });

  it("says an unknown id is not in the fleet, with a link to all machines", async () => {
    await show("nope");
    expect(screen.getByText("No machine nope in this fleet")).toBeDefined();
    expect(within(screen.getByRole("navigation", { name: "Breadcrumb" })).getByRole("link", { name: "All machines" }).getAttribute("href")).toBe("/settings/machines");
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  describe("a link that names a control", () => {
    const octo: MachineHeld = { logins: ["octo"], skill: false, default: "octo", gateway: { key: true, management: false }, vims: false };
    const online = { capabilities: { [OTHER]: { machine_settings: true, hosts: true } }, held: { [OTHER]: octo } };
    const scrollIntoView = Element.prototype.scrollIntoView;
    afterEach(() => {
      Element.prototype.scrollIntoView = scrollIntoView;
    });

    it("lands on Add token with the login filled in and the token field focused", async () => {
      await show(OTHER, { ...online, path: `/settings/machines/${OTHER}#github:billing-bot` });
      await waitFor(() => expect(document.activeElement).toBe(field("Token")));
      expect(field("Login").value).toBe("billing-bot");
    });

    it("files the token under the login the link named", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show(OTHER, { ...online, path: `/settings/machines/${OTHER}#github:billing-bot` });
      await waitFor(() => expect(field("Login").value).toBe("billing-bot"));
      type("Token", "ghp_secret");
      fireEvent.click(screen.getByRole("button", { name: "Add token" }));
      await screen.findByText("Token stored for billing-bot.");
      expect(calls).toEqual([{ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "github:billing-bot", value: "ghp_secret" } }]);
    });

    it("refuses a link's login that breaks the login rule: the rule shows and Add token stays off", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show(OTHER, { ...online, path: `/settings/machines/${OTHER}#github:bad%20login` });
      await waitFor(() => expect(field("Login").value).toBe("bad login"));
      type("Token", "ghp_secret");
      expect(screen.getByRole("alert").textContent).toMatch(/^A GitHub login is /);
      expect((screen.getByRole("button", { name: "Add token" }) as HTMLButtonElement).disabled).toBe(true);
      expect(calls).toEqual([]);
    });

    it("lands on a key's field and on a limit's field", async () => {
      const first = await show(OTHER, { ...online, path: `/settings/machines/${OTHER}#gateway-management` });
      await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("New gateway management key")));
      first.unmount();
      await show(OTHER, { ...online, path: `/settings/machines/${OTHER}#max_sessions` });
      await waitFor(() => expect(document.activeElement).toBe(field("Max sessions")));
    });

    it("lands on Override for a limit the machine inherits, changing nothing", async () => {
      await show(ME, { path: `/settings/machines/${ME}#max_sessions` });
      await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Override Max sessions" })));
      expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull();
    });

    it("lands on the Vims token's field, and on the Vims row itself when the machine is too old to take a token from here", async () => {
      const first = await show(OTHER, { ...online, path: `/settings/machines/${OTHER}#vims` });
      await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("New Vims token")));
      first.unmount();
      await show(OTHER, { capabilities: { [OTHER]: { machine_settings: true, hosts: false } }, held: { [OTHER]: octo }, path: `/settings/machines/${OTHER}#vims` });
      await waitFor(() => expect((document.activeElement as HTMLElement).dataset.land).toBe("vims"));
      expect(screen.queryByLabelText("New Vims token")).toBeNull();
    });

    it("lands on Install when a release is waiting", async () => {
      await show(OTHER, { ...online, records: [at(ME, 1), at(OTHER, 1, { version: "0.9.0", update_ready: "v0.9.1" })], path: `/settings/machines/${OTHER}#update` });
      await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Install" })));
    });

    it("lands on each limit the jump palette finds for this machine, under the label it shows there", async () => {
      const machines = fleet([at(ME, 1), at(OTHER, 1)], limited, {}, [ME, OTHER]);
      const found = settingsToFind({ machines, notify: { cards: true, desktop: false, away: true }, desktop: "ask", theme: "dark" }).filter((s) => s.href.startsWith(`/settings/machines/${OTHER}#`));
      expect(found.length).toBe(4);
      for (const setting of found) {
        const view = await show(OTHER, { ...online, path: setting.href });
        await waitFor(() => expect(document.activeElement).toBe(shown(setting.label)));
        view.unmount();
      }
    });

    it("scrolls the landed control into view once, not again on the next state", async () => {
      const scrolled = vi.fn();
      Element.prototype.scrollIntoView = scrolled;
      const view = await show(OTHER, { ...online, path: `/settings/machines/${OTHER}#gateway` });
      await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("New gateway key")));
      expect(scrolled).toHaveBeenCalledTimes(1);
      fireEvent.change(field("Name"), { target: { value: "desk" } });
      expect(name()).toBe("desk");
      expect(scrolled).toHaveBeenCalledTimes(1);
      view.unmount();
    });

    it("lands again, on Add token with the login kept, when the section unlocks after the page opens", async () => {
      let unlock: () => void = () => {};
      function Live() {
        const [capabilities, setCapabilities] = useState<Record<string, Capabilities>>({});
        unlock = () => setCapabilities(online.capabilities);
        const machines = fleet([at(ME, 1), at(OTHER, 1)], limited, {}, [ME, OTHER]);
        return <SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: limited, capabilities, held: online.held }, machines, here: ME })} machineId={OTHER} />;
      }
      await renderApp(<Live />, `/settings/machines/${OTHER}#github:billing-bot`);
      expect(screen.queryByLabelText("Token")).toBeNull();
      await waitFor(() => expect(document.activeElement).toBe(screen.getByText(/laptop is offline/)));
      act(() => unlock());
      expect(field("Login").value).toBe("billing-bot");
      await waitFor(() => expect(document.activeElement).toBe(field("Token")));
    });

    it("lands on the banner that says why while what the machine keeps is locked", async () => {
      await show(OTHER, { path: `/settings/machines/${OTHER}#github:billing-bot` });
      const banner = screen.getByText(/laptop is offline/);
      await waitFor(() => expect(document.activeElement).toBe(banner));
      expect(screen.queryByLabelText("Token")).toBeNull();
    });
  });
});

describe("fleet defaults", () => {
  const defaults = { max_sessions: 2, max_load_per_core: 2, min_free_disk: 50_000_000_000 };
  const oneOwn = { ...limited, fleet_limits: defaults, limits: { [OTHER]: { max_sessions: 3, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 } } };

  it("shows each fleet default beside the machine's own value, and counts the overrides", async () => {
    await show(OTHER, { given: oneOwn });
    expect(row("Max sessions").textContent).toContain("Fleet default 2");
    expect(field("Max sessions").value).toBe("3");
    expect(row("Max load per core").textContent).toContain("Fleet default 2.0");
    expect(row("Min free disk (GB)").textContent).toContain("Fleet default 50 GB");
    expect(inherits("Max load per core")).toBe(true);
    expect(screen.getByText(/ · 1 override$/)).toBeDefined();
  });

  it("starts an override at the fleet's value and sends it beside the ones still inherited", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(ME, { given: { ...oneOwn, limits: {} } });
    fireEvent.click(screen.getByRole("button", { name: "Override Max load per core" }));
    expect(field("Max load per core").value).toBe("2.0");
    fireEvent.click(screen.getByRole("button", { name: "Raise Max load per core" }));
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: `/api/machines/${ME}/limits`, method: "POST", body: { max_sessions: null, max_load_per_core: 2.5, min_free_disk_gb: null } }]);
  });

  it("puts one limit back on the fleet's default with Use default, clearing the last override", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(OTHER, { given: oneOwn });
    fireEvent.click(screen.getByRole("button", { name: "Use default for Max sessions" }));
    expect(inherits("Max sessions")).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: `/api/machines/${OTHER}/limits/clear`, method: "POST", body: undefined }]);
  });

  it("refuses an override that would read back as the fleet's default, and sends nothing", async () => {
    const calls = mockFetch();
    await show(OTHER, { given: oneOwn });
    type("Min free disk (GB)", "0");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(row("Min free disk (GB)").textContent).toContain("laptop cannot turn this fleet limit off. Set a value, or use the default."));
    expect(calls).toEqual([]);
  });

  it("says a machine is paused when the fleet's own limit is 0", async () => {
    await show(ME, { given: { ...limited, limits: {}, fleet_limits: { ...defaults, max_sessions: 0 } } });
    expect(within(row("Max sessions")).getByText(PAUSED_AT_0)).toBeDefined();
  });
});

describe("machine pause", () => {
  const taking = () => screen.getByRole<HTMLInputElement>("switch", { name: "Take new work" });
  const section = () => screen.getByRole("group", { name: "New work" });
  const paused = { ...limited, paused: [OTHER] };

  describe("landing from the jump palette", () => {
    const scrollIntoView = Element.prototype.scrollIntoView;
    const animate = Element.prototype.animate;
    afterEach(() => {
      Element.prototype.scrollIntoView = scrollIntoView;
      Element.prototype.animate = animate;
    });

    it("lands on the Take new work switch the jump palette finds for this machine, scrolls its row into view and lights it once", async () => {
      const scrolled = vi.fn();
      const lit = vi.fn();
      Element.prototype.scrollIntoView = scrolled;
      Element.prototype.animate = lit;
      const machines = fleet([at(ME, 1), at(OTHER, 1)], limited, {}, [ME, OTHER]);
      const found = settingsToFind({ machines, notify: { cards: true, desktop: false, away: true }, desktop: "ask", theme: "dark" }).find((s) => s.href === `/settings/machines/${OTHER}#pause`);
      expect(found?.label).toBe("Take new work");
      await show(OTHER, { path: found!.href });
      await waitFor(() => expect(document.activeElement).toBe(taking()));
      const target = section();
      expect(scrolled.mock.contexts).toEqual([target]);
      expect(lit.mock.contexts).toEqual([target]);
    });
  });

  it("puts the Take new work switch in the machine's own header", async () => {
    await show(OTHER);
    expect(within(screen.getByRole("region", { name: "laptop" })).getByRole("switch", { name: "Take new work" })).toBe(taking());
  });

  it("is on, with Taking work beside it, for a machine with no pause recorded", async () => {
    await show(OTHER);
    expect(taking().checked).toBe(true);
    const word = within(section()).getByText("Taking work");
    expect(word.className).not.toContain("text-(--set-warn)");
    expect(within(section()).queryByText("Paused")).toBeNull();
  });

  it("is off, with an amber Paused beside it, for a paused machine, and leaves its limits as they are", async () => {
    await show(OTHER, { given: paused });
    expect(taking().checked).toBe(false);
    const word = within(section()).getByText("Paused");
    expect(word.className).toContain("text-(--set-warn)");
    expect(within(section()).queryByText("Taking work")).toBeNull();
    expect(field("Max sessions").value).toBe("4");
    expect(screen.queryByText(PAUSED_AT_0)).toBeNull();
  });

  it("reflects only the pause: Max sessions 0 leaves the switch on at Taking work and says it is paused at 0 beside the limits", async () => {
    await show(OTHER, { given: { ...limited, limits: { [OTHER]: { max_sessions: 0, max_load_per_core: 1.5, min_free_disk: 20_000_000_000 } } } });
    expect(taking().checked).toBe(true);
    expect(within(section()).getByText("Taking work")).toBeDefined();
    expect(within(row("Max sessions")).getByText(PAUSED_AT_0)).toBeDefined();
  });

  it("says it is paused at 0 beside the limits whatever the switch says", async () => {
    await show(OTHER, { given: { ...paused, limits: { [OTHER]: { max_sessions: 0, max_load_per_core: 1.5, min_free_disk: 20_000_000_000 } } } });
    expect(taking().checked).toBe(false);
    expect(within(row("Max sessions")).getByText(PAUSED_AT_0)).toBeDefined();
  });

  it("saves the pause the moment the switch is turned off, showing it off while the call is out, with no review bar, and reads Paused once it is taken", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(OTHER);
    fireEvent.click(taking());
    expect(taking().checked).toBe(false);
    expect(taking().disabled).toBe(true);
    expect(bar()).toBeNull();
    await waitFor(() => expect(calls).toEqual([{ url: `/api/machines/${OTHER}/pause`, method: "POST", body: { paused: true } }]));
    await waitFor(() => expect(taking().disabled).toBe(false));
    expect(taking().checked).toBe(false);
    expect(within(section()).getByText("Paused")).toBeDefined();
    expect(bar()).toBeNull();
  });

  it("unpauses a paused machine the moment the switch is turned on, showing it on while the call is out", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(OTHER, { given: paused });
    fireEvent.click(taking());
    expect(taking().checked).toBe(true);
    expect(taking().disabled).toBe(true);
    await waitFor(() => expect(calls).toEqual([{ url: `/api/machines/${OTHER}/pause`, method: "POST", body: { paused: false } }]));
    await waitFor(() => expect(within(section()).getByText("Taking work")).toBeDefined());
  });

  it("keeps a pause out of a review bar that holds a limit edit", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(OTHER);
    type("Max sessions", "6");
    fireEvent.click(taking());
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(bar()?.textContent).toContain("1 change");
    expect(bar()?.textContent).not.toContain("Pause");
    expect(bar()?.textContent).not.toContain("Take new work");
  });

  it("shows the daemon's refusal on the pause row and goes back to what was saved", async () => {
    mockFetch(json(503, { error: "the acting coordinator cannot be reached" }));
    await show(OTHER);
    fireEvent.click(taking());
    const alert = await within(section()).findByRole("alert");
    expect(alert.textContent).toBe("the acting coordinator cannot be reached");
    expect(taking().checked).toBe(true);
    expect(within(section()).getByText("Taking work")).toBeDefined();
  });

  it("says on the switch what a paused machine takes and keeps", async () => {
    await show(OTHER);
    const text = document.getElementById(section().getAttribute("aria-describedby")!)!.textContent;
    expect(text).toContain("A paused laptop takes no new factory run, gate, review-gate round, Director session or ruling, and no task Foundry chooses a machine for. A task started on it by name still starts, work already on it carries on, and its limits stay as they are.");
    expect(text).not.toContain("does not act");
    expect(text).not.toContain("Max load per core");
  });

  describe("after a press", () => {
    async function live() {
      let change: (next: SharedSettings) => void = () => {};
      function Live() {
        const [given, setGiven] = useState(limited);
        change = setGiven;
        const machines = fleet([at(ME, 1), at(OTHER, 1)], given, {}, [ME, OTHER]);
        return <SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: given, protocol: MACHINE_PAUSE_SINCE }, machines, here: ME })} machineId={OTHER} />;
      }
      await renderApp(<Live />);
      return (seq: number, next: Partial<SharedSettings>) => act(() => change({ ...limited, seq, ...next }));
    }

    async function pressed() {
      mockFetch(new Response(null, { status: 204 }));
      const change = await live();
      fireEvent.click(taking());
      await waitFor(() => expect(taking().disabled).toBe(false));
      expect(taking().checked).toBe(false);
      return change;
    }

    it("follows the shared settings once they take the pause, and reads Taking work when another browser unpauses it", async () => {
      const change = await pressed();
      change(2, { paused: [OTHER] });
      expect(taking().checked).toBe(false);
      change(3, { paused: [] });
      expect(taking().checked).toBe(true);
      expect(within(section()).getByText("Taking work")).toBeDefined();
    });

    it("reads the shared settings once a newer copy arrives, even one that does not hold the pause", async () => {
      const change = await pressed();
      change(2, { paused: [ME] });
      expect(taking().checked).toBe(true);
      expect(within(section()).getByText("Taking work")).toBeDefined();
    });

    it("keeps showing the pause it sent while the shared settings are the copy it was pressed on", async () => {
      const change = await pressed();
      change(limited.seq, {});
      expect(taking().checked).toBe(false);
      expect(within(section()).getByText("Paused")).toBeDefined();
    });
  });

  describe("when another machine's page opens", () => {
    async function pressedOnOther() {
      let open: (id: string) => void = () => {};
      const machines = fleet([at(ME, 1), at(OTHER, 1)], limited, {}, [ME, OTHER]);
      function Live() {
        const [id, setId] = useState(OTHER);
        open = setId;
        return <SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: limited, protocol: MACHINE_PAUSE_SINCE }, machines, here: ME })} machineId={id} />;
      }
      await renderApp(<Live />);
      fireEvent.click(taking());
      return () => act(() => open(ME));
    }

    function expectOwnSwitch() {
      const header = within(screen.getByRole("region", { name: "studio" }));
      expect(header.getByRole("switch", { name: "Take new work" })).toBe(taking());
      expect(taking().checked).toBe(true);
      expect(taking().disabled).toBe(false);
      expect(within(section()).getByText("Taking work")).toBeDefined();
      expect(screen.queryByRole("alert")).toBeNull();
    }

    it("leaves a pause that was taken on its own machine", async () => {
      mockFetch(new Response(null, { status: 204 }));
      const openMe = await pressedOnOther();
      await waitFor(() => expect(taking().disabled).toBe(false));
      expect(taking().checked).toBe(false);
      openMe();
      expectOwnSwitch();
    });

    it("leaves a refusal on its own machine", async () => {
      mockFetch(json(503, { error: "the acting coordinator cannot be reached" }));
      const openMe = await pressedOnOther();
      await within(section()).findByRole("alert");
      openMe();
      expectOwnSwitch();
    });

    it.each([
      ["taken", () => new Response(null, { status: 204 })],
      ["refused", () => json(503, { error: "the acting coordinator cannot be reached" })],
    ])("leaves a pause %s after the move on its own machine", async (_, reply) => {
      let answer: (response: Response) => void = () => {};
      fakeDaemon({ [`POST /api/machines/${OTHER}/pause`]: () => new Promise<Response>((resolve) => (answer = resolve)) });
      const openMe = await pressedOnOther();
      expect(taking().disabled).toBe(true);
      openMe();
      expectOwnSwitch();
      await act(async () => {
        answer(reply());
        await new Promise((resolve) => setTimeout(resolve));
      });
      expectOwnSwitch();
    });

    it("keeps the next machine's own press when the first machine's answer arrives", async () => {
      let answer: (response: Response) => void = () => {};
      fakeDaemon({
        [`POST /api/machines/${OTHER}/pause`]: () => new Promise<Response>((resolve) => (answer = resolve)),
        [`POST /api/machines/${ME}/pause`]: () => new Promise<Response>(() => {}),
      });
      const openMe = await pressedOnOther();
      openMe();
      fireEvent.click(taking());
      await act(async () => {
        answer(json(503, { error: "the acting coordinator cannot be reached" }));
        await new Promise((resolve) => setTimeout(resolve));
      });
      expect(taking().checked).toBe(false);
      expect(taking().disabled).toBe(true);
      expect(screen.queryByRole("alert")).toBeNull();
    });
  });

  describe("when settings arrive while a pause is being saved", () => {
    const SEQ = 7;

    async function driven(paused: string[] = []) {
      const answers: Record<string, (response: Response) => void> = {};
      const out = (id: string) => () => new Promise<Response>((resolve) => (answers[id] = resolve));
      fakeDaemon({ [`POST /api/machines/${OTHER}/pause`]: out(OTHER), [`POST /api/machines/${ME}/pause`]: out(ME) });
      let change: (next: SharedSettings) => void = () => {};
      let go: (id: string) => void = () => {};
      function Live() {
        const [given, setGiven] = useState<SharedSettings>({ ...limited, seq: SEQ, paused });
        const [id, setId] = useState(OTHER);
        change = setGiven;
        go = setId;
        const machines = fleet([at(ME, 1), at(OTHER, 1)], given, {}, [ME, OTHER]);
        return <SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: given, protocol: MACHINE_PAUSE_SINCE }, machines, here: ME })} machineId={id} />;
      }
      await renderApp(<Live />);
      return {
        arrives: (seq: number, held: string[]) => act(() => change({ ...limited, seq, paused: held })),
        answered: (id: string, response = new Response(null, { status: 204 })) =>
          act(async () => {
            answers[id](response);
            await new Promise((resolve) => setTimeout(resolve));
          }),
        open: (id: string) => act(() => go(id)),
      };
    }

    function expectSwitch(word: "Paused" | "Taking work", busy = false) {
      expect(taking().checked).toBe(word === "Taking work");
      expect(taking().disabled).toBe(busy);
      expect(within(section()).getByText(word)).toBeDefined();
    }

    it("stays off after an unrelated edit, until the copy that holds the pause arrives", async () => {
      const { arrives, answered } = await driven();
      fireEvent.click(taking());
      arrives(SEQ + 1, []);
      expectSwitch("Paused", true);
      await answered(OTHER);
      expectSwitch("Paused");
      arrives(SEQ + 2, [OTHER]);
      expectSwitch("Paused");
      arrives(SEQ + 3, []);
      expectSwitch("Taking work");
    });

    it("stays on after an unrelated edit, until the copy that holds the end of the pause arrives", async () => {
      const { arrives, answered } = await driven([OTHER]);
      fireEvent.click(taking());
      arrives(SEQ + 1, [OTHER]);
      expectSwitch("Taking work", true);
      await answered(OTHER);
      expectSwitch("Taking work");
      arrives(SEQ + 2, []);
      expectSwitch("Taking work");
      arrives(SEQ + 3, [OTHER]);
      expectSwitch("Paused");
    });

    it.each([
      ["pause", [], [OTHER], "Paused", "Taking work"],
      ["end of a pause", [OTHER], [], "Taking work", "Paused"],
    ] as const)("follows the settings when the copy that holds the %s arrives before the save answers", async (_, before, after, pressed, undone) => {
      const { arrives, answered } = await driven([...before]);
      fireEvent.click(taking());
      arrives(SEQ + 1, [...after]);
      await answered(OTHER);
      expectSwitch(pressed);
      arrives(SEQ + 2, [...before]);
      expectSwitch(undone);
    });

    it.each([
      ["pause", [], [OTHER], "Taking work"],
      ["end of a pause", [OTHER], [], "Paused"],
    ] as const)("follows a change made elsewhere after the %s arrived, when both come before the save answers", async (_, before, after, undone) => {
      const { arrives, answered } = await driven([...before]);
      fireEvent.click(taking());
      arrives(SEQ + 1, [...after]);
      arrives(SEQ + 2, [...before]);
      await answered(OTHER);
      expectSwitch(undone);
    });

    it("keeps the pressed and the sent value on their own machine while another is open", async () => {
      const { arrives, answered, open } = await driven();
      fireEvent.click(taking());
      open(ME);
      expectSwitch("Taking work");
      open(OTHER);
      expectSwitch("Paused", true);
      open(ME);
      arrives(SEQ + 1, []);
      await answered(OTHER);
      expectSwitch("Taking work");
      open(OTHER);
      expectSwitch("Paused");
    });

    it("keeps a refusal on its own machine while another is open", async () => {
      const { answered, open } = await driven();
      fireEvent.click(taking());
      open(ME);
      await answered(OTHER, json(503, { error: "the acting coordinator cannot be reached" }));
      expectSwitch("Taking work");
      expect(screen.queryByRole("alert")).toBeNull();
      open(OTHER);
      expectSwitch("Taking work");
      expect(within(section()).getByRole("alert").textContent).toBe("the acting coordinator cannot be reached");
    });

    it("follows a change made elsewhere to a machine that was not open when its pause arrived", async () => {
      const { arrives, answered, open } = await driven();
      fireEvent.click(taking());
      open(ME);
      arrives(SEQ + 1, [OTHER]);
      arrives(SEQ + 2, []);
      await answered(OTHER);
      open(OTHER);
      expectSwitch("Taking work");
    });

    it("keeps both machines' presses when both saves are out at once", async () => {
      const { answered, open } = await driven();
      fireEvent.click(taking());
      open(ME);
      fireEvent.click(taking());
      await answered(OTHER);
      expectSwitch("Paused", true);
      await answered(ME, json(503, { error: "the acting coordinator cannot be reached" }));
      expectSwitch("Taking work");
      open(OTHER);
      expectSwitch("Paused");
      expect(screen.queryByRole("alert")).toBeNull();
    });

    it("keeps the end of a pause pressed before the copy that holds the pause arrived", async () => {
      const { arrives, answered } = await driven();
      fireEvent.click(taking());
      await answered(OTHER);
      fireEvent.click(taking());
      arrives(SEQ + 1, [OTHER]);
      await answered(OTHER);
      expectSwitch("Taking work");
      arrives(SEQ + 2, []);
      expectSwitch("Taking work");
    });

    it("goes back to the pause it saved when ending it is refused before a copy arrives, and clears the refusal on the next press", async () => {
      const { answered } = await driven();
      fireEvent.click(taking());
      await answered(OTHER);
      fireEvent.click(taking());
      await answered(OTHER, json(503, { error: "the acting coordinator cannot be reached" }));
      expectSwitch("Paused");
      expect(within(section()).getByRole("alert").textContent).toBe("the acting coordinator cannot be reached");
      fireEvent.click(taking());
      expectSwitch("Taking work", true);
      expect(screen.queryByRole("alert")).toBeNull();
    });

    it("follows a change made elsewhere to the first of two machines whose saves are out at once", async () => {
      const { arrives, answered, open } = await driven();
      fireEvent.click(taking());
      open(ME);
      fireEvent.click(taking());
      arrives(SEQ + 1, [OTHER]);
      arrives(SEQ + 2, []);
      await answered(OTHER);
      open(OTHER);
      expectSwitch("Taking work");
    });

    it("says the pause was not saved when the refusal has no message", async () => {
      const { answered } = await driven();
      fireEvent.click(taking());
      await answered(OTHER, json(503, { error: "" }));
      expectSwitch("Taking work");
      expect(within(section()).getByRole("alert").textContent).toBe("Pause was not saved.");
    });
  });

  it("disables the switch for a machine the fleet's list does not hold", async () => {
    const calls = mockFetch();
    await show(OTHER, { given: { ...limited, machines: [{ id: ME, name: "studio", address: "", key: "" }] } });
    expect(taking().disabled).toBe(true);
    fireEvent.click(taking());
    await act(async () => {});
    expect(calls).toEqual([]);
  });

  describe("when the acting coordinator is too old", () => {
    const reason = `A machine pause can be edited once the acting coordinator speaks protocol ${MACHINE_PAUSE_SINCE}`;

    async function behind(coordinator: number) {
      const calls = mockFetch();
      const machines = fleet([at(ME, 1), at(OTHER, 1)], limited, {}, [ME, OTHER]).map((m) => ({ ...m, acting: m.id === OTHER }));
      const state = { ...emptyState, synced: true, settings: limited, capabilities: {}, held: {}, protocol: MACHINE_PAUSE_SINCE, protocols: { [OTHER]: coordinator } };
      await renderApp(<SettingsMachine {...pageProps({ state, machines, here: ME })} machineId={OTHER} />);
      return calls;
    }

    it("disables the switch and says why, and a click sends nothing", async () => {
      const calls = await behind(MACHINE_PAUSE_SINCE - 1);
      expect(taking().disabled).toBe(true);
      expect(within(section()).getByText(reason)).toBeDefined();
      fireEvent.click(taking());
      await act(async () => {});
      expect(calls).toEqual([]);
    });

    it("leaves the switch editable when the acting coordinator speaks the pause's protocol", async () => {
      await behind(MACHINE_PAUSE_SINCE);
      expect(taking().disabled).toBe(false);
      expect(screen.queryByText(reason)).toBeNull();
    });
  });

  describe("the agent CLI updates", () => {
    const waiting: MachineHeld = { logins: [], skill: true, default: null, gateway: null, vims: null, cli_updates: [{ provider: "codex", installed: "0.179.0", latest: "0.180.0" }] };
    const update = () => screen.getByRole("region", { name: "Update" });
    const release = [at(ME, 1), at(OTHER, 1, { version: "0.9.0", update_ready: "v0.9.1" })];

    it("shows the Update section for a waiting CLI update alone, with this machine's rows and no release part", async () => {
      const calls = mockFetch(new Response(null, { status: 202 }));
      await show(OTHER, { held: { [OTHER]: waiting, [ME]: waiting } });
      expect(within(update()).getAllByRole("listitem").map((r) => r.getAttribute("aria-label"))).toEqual(["laptop Codex"]);
      expect(update().textContent).toContain("0.179.0 → 0.180.0");
      expect(within(update()).queryByRole("button", { name: "Install" })).toBeNull();
      expect(update().textContent).not.toContain("is ready");
      fireEvent.click(within(update()).getByRole("button", { name: "Update Codex" }));
      await waitFor(() => expect(update().textContent).toContain("Updating…"));
      expect(calls).toEqual([{ url: `/api/machines/${OTHER}/cli-update`, method: "POST", body: { provider: "codex" } }]);
    });

    it("keeps the section, saying Up to date with no button, once the only update has gone through", async () => {
      mockFetch(new Response(null, { status: 202 }));
      let receive: (held: Record<string, MachineHeld>) => void;
      const machines = fleet([at(ME, 1), at(OTHER, 1)], limited, {}, [ME, OTHER]);
      const Live = () => {
        const [held, setHeld] = useState<Record<string, MachineHeld>>({ [OTHER]: waiting });
        receive = setHeld;
        return <SettingsMachine {...pageProps({ state: { ...emptyState, synced: true, settings: limited, held }, machines, here: ME })} machineId={OTHER} />;
      };
      await renderApp(<Live />);
      fireEvent.click(within(update()).getByRole("button", { name: "Update Codex" }));
      await waitFor(() => expect(update().textContent).toContain("Updating…"));
      act(() => receive({ [OTHER]: { ...waiting, cli_updates: undefined } }));
      expect(within(update()).getByRole("listitem", { name: "laptop Codex" }).textContent).toContain("Up to date");
      expect(within(update()).queryByRole("button", { name: "Update Codex" })).toBeNull();
    });

    it("shows both when a release waits too", async () => {
      await show(OTHER, { records: release, held: { [OTHER]: waiting } });
      expect(update().textContent).toContain("v0.9.1 is ready");
      expect(within(update()).getByRole("button", { name: "Install" })).toBeDefined();
      expect(within(update()).getByRole("button", { name: "Update Codex" })).toBeDefined();
    });

    it("shows the release alone, with no list, for a record written before the field", async () => {
      await show(OTHER, { records: release, held: { [OTHER]: { ...waiting, cli_updates: undefined } } });
      expect(within(update()).getByRole("button", { name: "Install" })).toBeDefined();
      expect(within(update()).queryByRole("list")).toBeNull();
    });

    it("shows no section when neither waits, nor for a removed machine", async () => {
      await show(OTHER, { held: { [ME]: waiting } });
      expect(screen.queryByRole("region", { name: "Update" })).toBeNull();
      cleanup();
      await show(OTHER, { given: { ...limited, machines: limited.machines.filter((m) => m.id !== OTHER) }, held: { [OTHER]: waiting } });
      expect(screen.getByRole("heading", { name: OTHER })).toBeDefined();
      expect(screen.getByRole("group", { name: "New work" })).toBeDefined();
      expect(screen.queryByRole("region", { name: "Update" })).toBeNull();
    });

    it("reads Offline, with a button that cannot be pressed, for an offline machine", async () => {
      await show(OTHER, { online: [ME], held: { [OTHER]: waiting } });
      expect(within(update()).getByRole("listitem", { name: "laptop Codex" }).textContent).toContain("Offline");
      expect(within(update()).getByRole<HTMLButtonElement>("button", { name: "Update Codex" }).disabled).toBe(true);
    });
  });
});

describe("the machine's own header", () => {
  it("names the machine with its state, its place and its overrides, beside the other machines", async () => {
    await show(OTHER, { path: "/settings/machines/x" });
    const header = screen.getByRole("heading", { level: 3, name: "laptop" }).closest("header")!;
    expect(header.textContent).toContain("2nd in coordinator order");
    expect(header.textContent).toContain("3 overrides");
    expect(screen.getByRole("link", { name: "studio" }).getAttribute("href")).toBe(`/settings/machines/${ME}`);
    expect(screen.queryByText(/Local credentials/)).toBeNull();
  });
});

describe("a machine's page on a phone", () => {
  const phone = () => vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, media: query, addEventListener: () => {}, removeEventListener: () => {} }));
  const open = (label: string) => fireEvent.click(within(row(label)).getByRole("button", { expanded: false }));

  it("sums the machine up, then follows its frame's order", async () => {
    phone();
    await show(OTHER);
    const summary = within(screen.getByRole("group", { name: "Machine summary" }));
    expect(summary.getByText("Online · 2nd in coordinator order")).toBeDefined();
    expect(summary.getByText(/of 4 sessions running$/)).toBeDefined();
    expect(summary.getByText(/load per core · [\d.]+ GB free$/)).toBeDefined();
    const titles = screen.getAllByRole("heading").map((h) => h.textContent);
    expect(titles.slice(0, 4)).toEqual(["laptop", "Placement limits", "AI accounts", "On this machine"]);
    expect(screen.queryByRole("navigation", { name: "Breadcrumb" })).toBeNull();
    expect(screen.queryByText("Local credentials")).toBeNull();
    expect(screen.getByRole("link", { name: "Storage" }).getAttribute("href")).toBe(`/machines/${OTHER}/storage`);
    expect(screen.getByRole("link", { name: "Open Machines view" }).getAttribute("href")).toBe("/machines");
    expect(screen.getByRole("switch", { name: "Take new work" })).toBeDefined();
    expect(screen.getByRole("heading", { name: "Kept on this machine" })).toBeDefined();
  });

  it("opens a limit to set it, and gives it back to the fleet", async () => {
    phone();
    const own = settings({ ...limited, fleet_limits: { max_sessions: 2, max_load_per_core: 2, min_free_disk: 0 }, limits: { [OTHER]: { max_sessions: 4, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 } } });
    const calls = mockFetch(new Response(null, { status: 204 }));
    await show(OTHER, { given: own });
    expect(row("Max sessions").textContent).toContain("Fleet default · 2");
    expect(row("Max load per core").textContent).toContain("Inherited from fleet");
    expect(screen.queryByRole("spinbutton")).toBeNull();
    open("Max load per core");
    expect(within(row("Max load per core")).getByText(/load per core now$/)).toBeDefined();
    type("Max load per core", "1");
    expect(row("Max load per core").textContent).toContain("Fleet default · 2");
    open("Max sessions");
    fireEvent.click(screen.getByRole("button", { name: "Use default for Max sessions" }));
    expect(row("Max sessions").textContent).toContain("Inherited from fleet");
    fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toMatchObject({ max_load_per_core: 1 });
  });

  it("resets every limit at once and renames the machine from its summary", async () => {
    phone();
    await show(OTHER);
    fireEvent.click(reset());
    expect(limitLabels.every((label) => row(label).textContent?.includes("Inherited from fleet"))).toBe(true);
    expect(reset().disabled).toBe(true);
    type("Name", "attic");
    expect(bar()).not.toBeNull();
  });

  it("opens the limit a link names", async () => {
    phone();
    await show(OTHER, { path: `/settings/machines/${OTHER}#max_sessions` });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("spinbutton", { name: "Max sessions" })));
  });

  it("opens a limit again when a second link names it after it was closed", async () => {
    phone();
    const path = `/settings/machines/${OTHER}#max_sessions`;
    const { router } = await show(OTHER, { path });
    const input = () => screen.queryByRole("spinbutton", { name: "Max sessions" });
    fireEvent.click(within(row("Max sessions")).getByRole("button", { expanded: true }));
    expect(input()).toBeNull();
    await act(async () => router.history.push(path));
    await waitFor(() => expect(input()).not.toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(input()));
  });

  it("puts a link to an inherited limit on the button that overrides it", async () => {
    phone();
    await show(ME, { path: `/settings/machines/${ME}#max_sessions` });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Override Max sessions" })));
  });

  describe("taking new work", () => {
    const part = () => screen.getByRole("group", { name: "New work" });
    const taking = () => within(part()).getByRole<HTMLInputElement>("switch", { name: "Take new work" });

    it("saves the pause the moment the switch is turned off", async () => {
      phone();
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show(OTHER);
      fireEvent.click(taking());
      await waitFor(() => expect(calls).toEqual([{ url: `/api/machines/${OTHER}/pause`, method: "POST", body: { paused: true } }]));
      await waitFor(() => expect(taking().disabled).toBe(false));
      expect(taking().checked).toBe(false);
      expect(within(part()).getByText("Paused")).toBeDefined();
    });

    it("shows a refusal and turns the switch back", async () => {
      phone();
      mockFetch(json(503, { error: "the acting coordinator cannot be reached" }));
      await show(OTHER);
      fireEvent.click(taking());
      expect((await within(part()).findByRole("alert")).textContent).toBe("the acting coordinator cannot be reached");
      expect(taking().checked).toBe(true);
    });

    it("is locked, with the reason, while the acting coordinator is too old", async () => {
      phone();
      const calls = mockFetch();
      const machines = fleet([at(ME, 1), at(OTHER, 1)], limited, {}, [ME, OTHER]).map((m) => ({ ...m, acting: m.id === OTHER }));
      const state = { ...emptyState, synced: true, settings: limited, protocol: MACHINE_PAUSE_SINCE, protocols: { [OTHER]: MACHINE_PAUSE_SINCE - 1 } };
      await renderApp(<SettingsMachine {...pageProps({ state, machines, here: ME })} machineId={OTHER} />);
      expect(taking().disabled).toBe(true);
      expect(within(part()).getByText(`A machine pause can be edited once the acting coordinator speaks protocol ${MACHINE_PAUSE_SINCE}`)).toBeDefined();
      fireEvent.click(taking());
      await act(async () => {});
      expect(calls).toEqual([]);
    });
  });

  it("says why a limit at 0 stops work without opening it", async () => {
    phone();
    await show(OTHER, { given: settings({ ...limited, limits: { [OTHER]: { max_sessions: 0, max_load_per_core: 1, min_free_disk: 0 } } }) });
    expect(within(row("Max sessions")).getByText(PAUSED_AT_0)).toBeDefined();
  });
});

describe("a machine's page while the window crosses the phone's width", () => {
  const onPhone = () => screen.queryByRole("group", { name: "Machine summary" }) !== null;

  it("keeps the edits that are not saved yet, with their save bar", async () => {
    const widen = resizable();
    await show(OTHER);
    type("Name", "attic");
    type("Max sessions", "7");
    widen(false);
    expect(onPhone()).toBe(true);
    expect(bar()!.textContent).toContain("attic");
    expect(row("Max sessions").textContent).toContain("7");
    widen(true);
    expect(onPhone()).toBe(false);
    expect(bar()).not.toBeNull();
    expect(field("Max sessions").value).toBe("7");
    expect(field("Name").value).toBe("attic");
  });

  it("keeps a key being typed under Kept on this machine", async () => {
    const widen = resizable();
    const held: MachineHeld = { logins: ["octo"], skill: true, default: "octo", gateway: { key: true, management: false }, vims: true, notify_webhook: false };
    await show(OTHER, { capabilities: { [OTHER]: { machine_settings: true, hosts: false } }, held: { [OTHER]: held } });
    fireEvent.click(screen.getByRole("button", { name: "Replace gateway key" }));
    const typed = () => document.querySelector<HTMLInputElement>("input[type=password]");
    fireEvent.change(typed()!, { target: { value: "half a key" } });
    widen(false);
    expect(onPhone()).toBe(true);
    expect(typed()?.value).toBe("half a key");
    widen(true);
    expect(typed()?.value).toBe("half a key");
  });

  it("keeps the command to run on a machine being added", async () => {
    const widen = resizable();
    mockFetch(json(201, { code: "K7QX3M9PRT", command: "foundryd join 100.101.102.103 K7QX3M9PRT", expires_in_secs: 600, address: "100.64.0.9" }));
    await show(OTHER);
    fireEvent.click(screen.getByRole("button", { name: "Add machine" }));
    fireEvent.change(screen.getByPlaceholderText(/^Tailscale name/), { target: { value: "trilogy-mac" } });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await screen.findByText("foundryd join 100.101.102.103 K7QX3M9PRT");
    widen(false);
    expect(screen.getByText("foundryd join 100.101.102.103 K7QX3M9PRT")).toBeDefined();
    widen(true);
    expect(screen.getByText("foundryd join 100.101.102.103 K7QX3M9PRT")).toBeDefined();
  });

  it("keeps why a pause was refused", async () => {
    const widen = resizable();
    mockFetch(json(503, { error: "the acting coordinator cannot be reached" }));
    await show(OTHER);
    const part = () => within(screen.getByRole("group", { name: "New work" }));
    fireEvent.click(part().getByRole("switch", { name: "Take new work" }));
    await part().findByRole("alert");
    widen(false);
    expect(part().getByRole("alert").textContent).toBe("the acting coordinator cannot be reached");
  });
});
