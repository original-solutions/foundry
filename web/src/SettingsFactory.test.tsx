import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import type { QueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FactoryOverview, FactorySettings, FactoryStatus } from "./api";
import { factoryKey } from "./factory";
import { emptyState, fleet, type MachineView } from "./fleet";
import { EFFORTS, MIN_PROTOCOL, POLL_SECONDS_MAX, POLL_SECONDS_MIN } from "./generated/limits";
import type { MachineHeld } from "./generated/wire";
import { SettingsFactory } from "./SettingsFactory";
import { pickSetting } from "./settingSpots";
import { ME, OTHER, sample, settings, workspace } from "./test-fixtures";
import { json, mockFetch, pageProps, renderApp } from "./test-utils";

const open = vi.hoisted(() => ({ builds: false, seats: false, sessions: false }));

vi.mock("./generated/limits", async (importOriginal) => ({ ...(await importOriginal<typeof import("./generated/limits")>()), CODEX_OPEN: open }));

afterEach(() => {
  vi.unstubAllGlobals();
  Object.assign(open, { builds: false, seats: false, sessions: false });
});

const saved: FactorySettings = { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "opus", effort: "high" };
const overview = (over: Partial<FactorySettings> = {}): FactoryOverview => ({ settings: { ...saved, ...over }, projects: [] });

const quiet: FactoryStatus = { project: "p1", pass: 4, holds: true, generation: 1, not_holding: null, idle: null, owner_ignored: false, ready: [], feedback_waiting: [], runs: [], held_up: [], gate_infra: [], finished: [], foreign: [], credential: null };

const bar = () => screen.queryByRole("region", { name: "Unsaved changes" });
const control = (label: string) => screen.getAllByLabelText(label).find((el) => el.closest("[data-row]"))! as HTMLInputElement;
const row = (label: string) => control(label).closest("[data-row]") as HTMLElement;
const shown = (label: string) => (control(label).tagName === "BUTTON" ? control(label).textContent : control(label).value);
const pickModel = (trigger: HTMLElement, value: string) => {
  fireEvent.click(trigger);
  const popover = within(screen.getByTestId("model-picker-popover"));
  const known = within(popover.getByRole("group", { name: "Models" })).queryByRole("button", { name: value });
  if (known) return fireEvent.click(known);
  const custom = popover.queryByRole("button", { name: "Custom model…" });
  if (custom) fireEvent.click(custom);
  const input = popover.getByRole("textbox", { name: "Custom model" });
  fireEvent.change(input, { target: { value } });
  fireEvent.keyDown(input, { key: "Enter" });
};
const type = (label: string, value: string) => (control(label).tagName === "BUTTON" ? pickModel(control(label), value) : fireEvent.change(control(label), { target: { value } }));

async function show(...answers: Response[]) {
  const calls = mockFetch(json(200, overview()), ...answers);
  const view = await renderApp(<SettingsFactory {...pageProps()} />);
  await screen.findByLabelText("Runs at once");
  return { calls, client: view.client as QueryClient };
}

const overviewChanges = (client: QueryClient, over: Partial<FactorySettings>) =>
  act(async () => {
    client.setQueryData(factoryKey, overview(over));
    await new Promise((resolve) => setTimeout(resolve, 0));
  });

async function showHeld() {
  let answer: (r: Response) => void = () => {};
  const pending = new Promise<Response>((resolve) => (answer = resolve));
  mockFetch(json(200, overview()));
  const fetchMock = globalThis.fetch as unknown as ReturnType<typeof vi.fn<(url: string, init?: RequestInit) => Promise<Response>>>;
  const first = fetchMock.getMockImplementation()!;
  fetchMock.mockImplementation(async (url: string, init?: RequestInit) => (init?.method === "POST" ? pending : first(url, init)));
  const view = await renderApp(<SettingsFactory {...pageProps()} />);
  await screen.findByLabelText("Runs at once");
  return { answer: (r: Response) => act(async () => answer(r)), client: view.client as QueryClient };
}

describe("SettingsFactory", () => {
  it("lands on the field a link names, once the settings arrive", async () => {
    mockFetch(json(200, overview()));
    await renderApp(<SettingsFactory {...pageProps()} />, "/settings/factory#poll_seconds");
    await waitFor(() => expect(document.activeElement).toBe(control("Poll seconds")));
  });

  it("lands again when the same field is picked again later", async () => {
    mockFetch(json(200, overview()));
    const { router } = await renderApp(<SettingsFactory {...pageProps()} />, "/settings/factory#poll_seconds");
    await waitFor(() => expect(document.activeElement).toBe(control("Poll seconds")));
    control("Model").focus();
    await act(() => router.navigate(pickSetting("/settings/factory#poll_seconds")));
    await waitFor(() => expect(document.activeElement).toBe(control("Poll seconds")));
  });

  it("lands on the model pool's select", async () => {
    mockFetch(json(200, overview()));
    await renderApp(<SettingsFactory {...pageProps()} />, "/settings/factory#pool");
    await waitFor(() => expect(document.activeElement?.tagName).toBe("SELECT"));
  });

  it("shows today's fields from the overview, and no review bar until the first edit", async () => {
    await show();
    expect(control("Runs at once").value).toBe("3");
    expect((screen.getByLabelText("Max gates") as HTMLInputElement).value).toBe("2");
    expect(shown("Model")).toBe("opus");
    expect((screen.getByLabelText("Claim new issues") as HTMLInputElement).checked).toBe(true);
    expect(bar()).toBeNull();

    type("Runs at once", "4");
    expect(bar()?.textContent).toContain("1 change");
    expect(bar()?.textContent).toContain("Runs at once 3 → 4");
    expect(row("Runs at once").getAttribute("data-changed")).toBe("true");
    expect(row("Model").getAttribute("data-changed")).toBeNull();
  });

  it("opens with a read-only Status section ahead of the form, outside the review bar", async () => {
    await show();
    const status = await screen.findByRole("region", { name: "Status" });
    expect(within(status).getByText("No factory status yet.")).toBeDefined();
    expect(status.compareDocumentPosition(control("Runs at once")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    type("Runs at once", "4");
    expect(within(bar()!).queryByText(/Status/)).toBeNull();
    expect(status.contains(bar())).toBe(false);
  });

  it("hands its Status section the page's live statuses, machines and samples", async () => {
    const answer: FactoryOverview = { settings: saved, projects: [{ id: "p1", name: "foundry", factory: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }, writer: ME, status: { ...quiet, idle: "stale reason" } }] };
    mockFetch(json(200, answer));
    const given = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }] });
    const refusing = sample(ME, 3);
    if (refusing.kind !== "machine_sample") throw new Error("not a sample");
    const records = [workspace(ME, "w1", "fix login"), { ...refusing, body: { ...refusing.body, archive_refused: [{ workspace: "w1", reason: "it has 2 unpushed commits" }] } }];
    const state = { ...emptyState, synced: true, records, settings: given, factory: { p1: { ...quiet, idle: "live reason" } } };
    await renderApp(<SettingsFactory {...pageProps({ state, machines: fleet(records, given) })} />);
    const status = await screen.findByRole("region", { name: "Status" });
    expect(await within(status).findByText("Idle: live reason")).toBeDefined();
    expect(status.textContent).not.toContain("stale reason");
    expect(within(within(status).getByRole("list", { name: "Workspaces the tidy will not archive" })).getByRole("listitem").textContent).toBe("fix login on studio: it has 2 unpushed commits");
  });

  it("keeps the overview it read, and an unsaved edit, when a live status or settings change arrives", async () => {
    const calls = mockFetch(json(200, overview()), json(200, overview({ model: "sonnet" })));
    function Live() {
      const [state, setState] = useState({ ...emptyState, synced: true });
      const tick = () => setState((s) => ({ ...s, factory: { p1: quiet }, settings: { ...s.settings, seq: s.settings.seq + 1 } }));
      return (
        <>
          <button onClick={tick}>tick</button>
          <SettingsFactory {...pageProps({ state })} />
        </>
      );
    }
    await renderApp(<Live />);
    await screen.findByLabelText("Runs at once");
    type("Model", "fable");
    fireEvent.click(screen.getByRole("button", { name: "tick" }));
    await act(async () => new Promise((resolve) => setTimeout(resolve, 0)));
    expect(calls.filter((c) => c.url === "/api/factory")).toHaveLength(1);
    expect(shown("Model")).toBe("fable");
  });

  it("says each interval's unit", async () => {
    await show();
    expect(row("Feedback seconds").textContent).toContain("seconds");
    expect(row("Poll seconds").textContent).toContain("seconds");
  });

  it("shows Claim new issues as a switch that is on and reads Claiming, and off reading Paused, and a click waits in the bar", async () => {
    await show();
    const claim = screen.getByRole("switch", { name: "Claim new issues" });
    expect((claim as HTMLInputElement).checked).toBe(true);
    expect(within(row("Claim new issues")).getByText("Claiming")).toBeDefined();
    fireEvent.click(claim);
    expect((claim as HTMLInputElement).checked).toBe(false);
    expect(within(row("Claim new issues")).getByText("Paused")).toBeDefined();
    expect(within(row("Claim new issues")).queryByText("Claiming")).toBeNull();
    expect(bar()?.textContent).toContain("Claim new issues on → off");
  });

  it("steps each number with its Lower and Raise buttons, and the step waits in the bar", async () => {
    await show();
    fireEvent.click(screen.getByRole("button", { name: "Raise Runs at once" }));
    expect(control("Runs at once").value).toBe("4");
    fireEvent.click(screen.getByRole("button", { name: "Lower Max gates" }));
    expect(control("Max gates").value).toBe("1");
    fireEvent.click(screen.getByRole("button", { name: "Lower Poll seconds" }));
    expect(control("Poll seconds").value).toBe("25");
    fireEvent.click(screen.getByRole("button", { name: "Raise Feedback seconds" }));
    expect(control("Feedback seconds").value).toBe("360");
    expect(bar()?.textContent).toContain("4 changes");
    expect(bar()?.textContent).toContain("Runs at once 3 → 4");
    expect(bar()?.textContent).toContain("Feedback interval 300 → 360");
    fireEvent.click(screen.getByRole("button", { name: "Lower Runs at once" }));
    expect(bar()?.textContent).not.toContain("Runs at once");
  });

  it("draws a bar per slot for Runs at once and Gates at once, and marks the slots an edit adds or drops", async () => {
    await show();
    const slots = (label: string, kind?: string) => row(label).querySelectorAll(kind ? `[data-slot="${kind}"]` : "[data-slot]").length;
    expect(slots("Runs at once")).toBe(3);
    expect(slots("Max gates")).toBe(2);
    expect(slots("Poll seconds")).toBe(0);
    type("Runs at once", "5");
    expect(slots("Runs at once", "kept")).toBe(3);
    expect(slots("Runs at once", "added")).toBe(2);
    type("Max gates", "1");
    expect(slots("Max gates", "kept")).toBe(1);
    expect(slots("Max gates", "dropped")).toBe(1);
    type("Max gates", "");
    expect(slots("Max gates")).toBe(0);
  });

  it("reads each interval in hours, minutes and seconds as it is typed", async () => {
    await show();
    expect(row("Poll seconds").textContent).toContain("every 30 s");
    expect(row("Feedback seconds").textContent).toContain("every 5 min");
    type("Feedback seconds", "90");
    expect(row("Feedback seconds").textContent).toContain("every 1 min 30 s");
    type("Feedback seconds", "");
    expect(row("Feedback seconds").textContent).not.toContain("every");
  });

  it("lands on a number's field, not on its Lower button", async () => {
    mockFetch(json(200, overview()));
    await renderApp(<SettingsFactory {...pageProps()} />, "/settings/factory#max_runs");
    await waitFor(() => expect(document.activeElement).toBe(control("Runs at once")));
  });

  it("names the runs control Runs at once, as its row does", async () => {
    await show();
    expect(screen.getByRole("spinbutton", { name: "Runs at once" })).toBeDefined();
  });

  it("counts each number's steps from 0, so the field's arrow keys land on the same multiples of the step as its Lower and Raise buttons", async () => {
    await show();
    const steps = ["Runs at once", "Max gates", "Poll seconds", "Feedback seconds"].map((name) => {
      const field = screen.getByRole("spinbutton", { name }) as HTMLInputElement;
      return [name, field.min, field.step];
    });
    expect(steps).toEqual([
      ["Runs at once", "0", "1"],
      ["Max gates", "0", "1"],
      ["Poll seconds", "0", "5"],
      ["Feedback seconds", "0", "60"],
    ]);
  });

  it("sends one whole object, built from the overview plus the edits, and the bar leaves", async () => {
    const { calls } = await show(json(200, { settings: { ...saved, max_runs: 4, paused: true } }), json(200, overview({ max_runs: 4, paused: true })));
    fireEvent.click(screen.getByLabelText("Claim new issues"));
    type("Runs at once", "4");
    expect(bar()?.textContent).toContain("2 changes");
    expect(bar()?.textContent).toContain("Claim new issues on → off");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(bar()).toBeNull());
    const posts = calls.filter((c) => c.method === "POST");
    expect(posts).toEqual([
      {
        url: "/api/factory/settings",
        method: "POST",
        body: { paused: true, model: "opus", effort: "high", max_runs: 4, max_gates: 2, poll_seconds: 30, feedback_seconds: 300, pool: "ignore" },
      },
    ]);
    expect(control("Runs at once").value).toBe("4");
  });

  it("sends an out-of-range field, and the daemon's refusal naming it stays beside its field and in the bar", async () => {
    const said = "the poll interval is a whole number of seconds from 10 to 60";
    const { calls } = await show(json(422, { error: said, field: "poll_seconds" }));
    type("Poll seconds", "5");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(row("Poll seconds").textContent).toContain(said));
    expect(bar()?.textContent).toContain(said);
    expect(bar()?.textContent).toContain("Poll interval 30 → 5");
    expect(calls.filter((c) => c.method === "POST")).toEqual([
      { url: "/api/factory/settings", method: "POST", body: { paused: false, model: "opus", effort: "high", max_runs: 3, max_gates: 2, poll_seconds: 5, feedback_seconds: 300, pool: "ignore" } },
    ]);
    expect(row("Runs at once").textContent).not.toContain("whole number");

    type("Poll seconds", "20");
    expect(row("Poll seconds").textContent).not.toContain(said);
    expect(bar()?.textContent).not.toContain(said);
  });

  it.each([
    ["Poll seconds", "5", "poll_seconds", "the poll interval is a whole number of seconds from 10 to 60"],
    ["Runs at once", "", "max_runs", "the number of runs at once is a whole number from 0 to 4294967295"],
    ["Max gates", "1.5", "max_gates", "the number of gates at once is a whole number from 0 to 4294967295"],
    ["Feedback seconds", "", "feedback_seconds", "the feedback interval is a whole number of seconds from 0 to 18446744073709551615"],
    ["Model", "-x", "model", 'a model is one word that does not start with "-"'],
    ["Effort", "max", "effort", "an effort is one of low, medium, high, xhigh or max"],
  ])("sends %s of %j and shows the daemon's refusal naming %s beside its field", async (label, value, key, message) => {
    const { calls } = await show(json(422, { error: message, field: key }));
    type(label, value);
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(row(label).textContent).toContain(message));
    expect(calls.filter((c) => c.method === "POST")).toHaveLength(1);
  });

  it("sends a blank number as null, for the daemon to refuse", async () => {
    const { calls } = await show(json(422, { error: "the number of runs at once is a whole number from 0 to 4294967295", field: "max_runs" }));
    type("Runs at once", "");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(calls.filter((c) => c.method === "POST")).toHaveLength(1));
    expect(calls.find((c) => c.method === "POST")?.body).toMatchObject({ max_runs: null });
  });

  it("shows a refusal that names no field of the form as the general refusal beside Save", async () => {
    await show(json(422, { error: "the factory settings are not taken", field: "colour" }), json(422, { error: "the factory settings are sent whole" }));
    type("Runs at once", "4");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()!.querySelector("[data-beside='save']")?.textContent).toContain("the factory settings are not taken"));
    expect(row("Runs at once").textContent).not.toContain("not taken");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()!.querySelector("[data-beside='save']")?.textContent).toContain("sent whole"));
  });

  describe("Claim new issues, on the shared switch", () => {
    it("draws its track on in the accent tone while claiming, as Projects' Factory switch does, and off while paused", async () => {
      await show();
      const claim = screen.getByRole("switch", { name: "Claim new issues" });
      const track = () => claim.parentElement!.querySelector<HTMLElement>("[data-switch-track]")!;
      expect(track().hasAttribute("data-checked")).toBe(true);
      expect(track().className).toContain("bg-(--set-accent)/20");
      fireEvent.click(claim);
      expect(track().hasAttribute("data-checked")).toBe(false);
      expect(within(row("Claim new issues")).getByText("Paused")).toBeDefined();
    });

    it("loads a paused factory off and reading Paused, and turning it on sends paused false", async () => {
      const calls = mockFetch(json(200, overview({ paused: true })), json(200, { settings: saved }), json(200, overview()));
      await renderApp(<SettingsFactory {...pageProps()} />);
      await screen.findByLabelText("Runs at once");
      const claim = screen.getByRole("switch", { name: "Claim new issues" }) as HTMLInputElement;
      expect(claim.checked).toBe(false);
      expect(within(row("Claim new issues")).getByText("Paused")).toBeDefined();
      fireEvent.click(claim);
      expect(claim.checked).toBe(true);
      expect(within(row("Claim new issues")).getByText("Claiming")).toBeDefined();
      expect(bar()?.textContent).toContain("Claim new issues off → on");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(calls.find((c) => c.method === "POST")?.body).toMatchObject({ paused: false });
    });
  });

  describe("the pool setting", () => {
    const POOL = "When the model pool is spent";
    const select = () => control(POOL) as unknown as HTMLSelectElement;

    it("offers Claim as usual and Hold back issues without priority:high, and reads settings that name no pool as Claim as usual", async () => {
      await show();
      expect(select().tagName).toBe("SELECT");
      expect(Array.from(select().options).map((o) => [o.value, o.textContent])).toEqual([
        ["ignore", "Claim as usual"],
        ["defer_bulk", "Hold back issues without priority:high"],
      ]);
      expect(select().value).toBe("ignore");
      expect(screen.getByRole("combobox", { name: POOL })).toBeDefined();
      expect(bar()).toBeNull();
    });

    it("shows defer_bulk when the overview holds it", async () => {
      mockFetch(json(200, overview({ pool: "defer_bulk" })));
      await renderApp(<SettingsFactory {...pageProps()} />);
      await screen.findByLabelText("Runs at once");
      expect(select().value).toBe("defer_bulk");
    });

    it("joins the review bar, and Save sends it with the other factory settings", async () => {
      const { calls } = await show(json(200, { settings: { ...saved, pool: "defer_bulk" } }), json(200, overview({ pool: "defer_bulk" })));
      fireEvent.change(select(), { target: { value: "defer_bulk" } });
      expect(row(POOL).getAttribute("data-changed")).toBe("true");
      expect(within(bar()!).getByText(`${POOL} Claim as usual → Hold back issues without priority:high`)).toBeDefined();
      expect(calls.filter((c) => c.method === "POST")).toHaveLength(0);

      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(calls.filter((c) => c.method === "POST")).toEqual([
        {
          url: "/api/factory/settings",
          method: "POST",
          body: { paused: false, model: "opus", effort: "high", max_runs: 3, max_gates: 2, poll_seconds: 30, feedback_seconds: 300, pool: "defer_bulk" },
        },
      ]);
      expect(select().value).toBe("defer_bulk");
    });

    it("turns holding back off: Claim as usual joins the bar and Save sends ignore", async () => {
      const calls = mockFetch(json(200, overview({ pool: "defer_bulk" })), json(200, { settings: saved }), json(200, overview()));
      await renderApp(<SettingsFactory {...pageProps()} />);
      await screen.findByLabelText("Runs at once");
      fireEvent.change(select(), { target: { value: "ignore" } });
      expect(select().value).toBe("ignore");
      expect(within(bar()!).getByText(`${POOL} Hold back issues without priority:high → Claim as usual`)).toBeDefined();
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(calls.find((c) => c.method === "POST")?.body).toMatchObject({ pool: "ignore" });
      expect(select().value).toBe("ignore");
    });

    it("sends the held pool with an edit to another field", async () => {
      const { calls } = await (async () => {
        const made = mockFetch(json(200, overview({ pool: "defer_bulk" })), json(200, { settings: { ...saved, pool: "defer_bulk", max_runs: 4 } }), json(200, overview({ pool: "defer_bulk", max_runs: 4 })));
        await renderApp(<SettingsFactory {...pageProps()} />);
        await screen.findByLabelText("Runs at once");
        return { calls: made };
      })();
      type("Runs at once", "4");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(calls.find((c) => c.method === "POST")?.body).toMatchObject({ pool: "defer_bulk", max_runs: 4 });
    });

    it("puts Claim as usual back on Discard", async () => {
      await show();
      fireEvent.change(select(), { target: { value: "defer_bulk" } });
      fireEvent.click(screen.getByRole("button", { name: "Discard" }));
      expect(bar()).toBeNull();
      expect(select().value).toBe("ignore");
    });

    it("says in its help what holding back does, and that an unread pool holds nothing back", async () => {
      await show();
      expect(row(POOL).textContent).toContain(
        "Hold back issues without priority:high leaves them unclaimed while the gateway reads every account cooling down, or none enabled. A gateway that cannot be read holds nothing back.",
      );
    });

    it("shows a refusal from an acting coordinator too old for the pool setting beside Save, and keeps the change", async () => {
      const said = "studio cannot pass the pool setting on to laptop, the acting coordinator, which speaks protocol 15: the pool setting needs protocol 16";
      await show(json(409, { error: said }));
      fireEvent.change(select(), { target: { value: "defer_bulk" } });
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()!.querySelector("[data-beside='save']")?.textContent).toContain(said));
      expect(row(POOL).textContent).not.toContain(said);
      expect(select().value).toBe("defer_bulk");
      expect(bar()?.textContent).toContain(`${POOL} Claim as usual → Hold back issues without priority:high`);
    });

    it("shows the daemon's refusal naming pool beside its field", async () => {
      const said = 'the pool setting is "ignore" or "defer_bulk"';
      await show(json(422, { error: said, field: "pool" }));
      fireEvent.change(select(), { target: { value: "defer_bulk" } });
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(row(POOL).textContent).toContain(said));
      expect(bar()?.textContent).toContain(`${POOL} Claim as usual → Hold back issues without priority:high`);
      expect(row("Runs at once").textContent).not.toContain(said);
    });

    it("follows the overview while untouched", async () => {
      const { client } = await show();
      await overviewChanges(client, { pool: "defer_bulk" });
      expect(select().value).toBe("defer_bulk");
      expect(bar()).toBeNull();
    });
  });

  it("takes the poll row's range from the generated limits", async () => {
    await show();
    expect(row("Poll seconds").textContent).toContain(`from ${POLL_SECONDS_MIN} to ${POLL_SECONDS_MAX} seconds`);
  });

  it("says why when the overview cannot be read, with no form and no Loading", async () => {
    mockFetch(json(500, { error: "the factory could not be read" }));
    await renderApp(<SettingsFactory {...pageProps()} />);
    expect((await screen.findByRole("alert")).textContent).toBe("Could not read the factory settings: the factory could not be read.");
    expect(screen.queryByText("Loading…")).toBeNull();
    expect(screen.queryByLabelText("Runs at once")).toBeNull();
  });

  it("keeps the change and shows the daemon's refusal beside Save when it names no field", async () => {
    await show(json(409, { error: "the coordinator holds the settings" }));
    type("Runs at once", "4");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    const beside = await waitFor(() => {
      const found = bar()!.querySelector("[data-beside='save']")!;
      expect(found.textContent).toContain("the coordinator holds the settings");
      return found;
    });
    expect(beside).toBeDefined();
    expect(bar()?.textContent).toContain("Runs at once 3 → 4");
  });

  it("marks a row whose field changed elsewhere while it is being edited, and Save asks again", async () => {
    const { calls, client } = await show(json(200, { settings: { ...saved, max_runs: 5 } }), json(200, overview({ max_runs: 5 })));
    type("Runs at once", "5");
    await overviewChanges(client, { max_runs: 4 });
    expect(row("Runs at once").textContent).toContain("changed elsewhere");
    expect(row("Runs at once").getAttribute("data-stale")).toBe("true");
    expect(control("Runs at once").value).toBe("5");
    expect(bar()?.textContent).toContain("Runs at once 4 → 5");

    fireEvent.click(screen.getByRole("button", { name: "Look again" }));
    await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
    expect(calls.filter((c) => c.method === "POST")).toHaveLength(0);

    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(calls.filter((c) => c.method === "POST")).toHaveLength(1));
    expect(calls.find((c) => c.method === "POST")?.body).toMatchObject({ max_runs: 5 });
  });

  it("does not mark a field that changed elsewhere while it was untouched", async () => {
    const { client } = await show();
    await overviewChanges(client, { max_runs: 4 });
    expect(row("Runs at once").getAttribute("data-stale")).toBeNull();
    expect(bar()).toBeNull();
  });

  it("lets untouched fields follow the overview, and keeps what was typed", async () => {
    const { client } = await show();
    type("Max gates", "9");
    await overviewChanges(client, { model: "sonnet", max_gates: 1, max_runs: 6 });
    expect(shown("Model")).toBe("sonnet");
    expect(control("Runs at once").value).toBe("6");
    expect((screen.getByLabelText("Max gates") as HTMLInputElement).value).toBe("9");
    expect(bar()?.textContent).toContain("Gates at once 1 → 9");
    expect(bar()?.textContent).not.toContain("Runs at once");
  });

  it("puts back the newest saved values on Discard", async () => {
    const { client } = await show();
    type("Max gates", "9");
    await overviewChanges(client, { max_gates: 1 });
    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    expect(bar()).toBeNull();
    expect((screen.getByLabelText("Max gates") as HTMLInputElement).value).toBe("1");
  });

  it("treats 05 as 5, so no change is listed", async () => {
    await show();
    type("Runs at once", "03");
    expect(bar()).toBeNull();
  });

  it("lists a change in the bar under its row label", async () => {
    await show();
    type("Model", "sonnet");
    expect(within(bar()!).getByText("Model opus → sonnet")).toBeDefined();
  });

  it("sends a model typed with a space after it as one word", async () => {
    const { calls } = await show(json(200, { settings: { ...saved, model: "sonnet" } }), json(200, overview({ model: "sonnet" })));
    type("Model", "sonnet ");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(calls.filter((c) => c.method === "POST")).toHaveLength(1));
    expect(calls.find((c) => c.method === "POST")?.body).toMatchObject({ model: "sonnet" });
  });

  it("clears the stale mark when the field is edited again after it went stale", async () => {
    const { client } = await show();
    type("Runs at once", "5");
    await overviewChanges(client, { max_runs: 4 });
    expect(row("Runs at once").getAttribute("data-stale")).toBe("true");
    type("Runs at once", "6");
    expect(row("Runs at once").getAttribute("data-stale")).toBeNull();
    expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
  });

  it("asks again after a look when the field moves again, and the look lets the row stop being stale", async () => {
    const { calls, client } = await show(json(200, { settings: { ...saved, max_runs: 5 } }), json(200, overview({ max_runs: 5 })));
    type("Runs at once", "5");
    await overviewChanges(client, { max_runs: 4 });
    fireEvent.click(screen.getByRole("button", { name: "Look again" }));
    expect(row("Runs at once").getAttribute("data-stale")).toBeNull();
    expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();

    await overviewChanges(client, { max_runs: 7 });
    expect(row("Runs at once").getAttribute("data-stale")).toBe("true");
    expect(screen.getByRole("button", { name: "Look again" })).toBeDefined();
    await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
    expect(calls.filter((c) => c.method === "POST")).toHaveLength(0);
  });

  it("asks again when a second, different field goes stale after a look", async () => {
    const { client } = await show();
    type("Runs at once", "5");
    type("Max gates", "9");
    await overviewChanges(client, { max_runs: 4 });
    fireEvent.click(screen.getByRole("button", { name: "Look again" }));
    expect(screen.getByRole("button", { name: "Save 2 changes" })).toBeDefined();
    await overviewChanges(client, { max_runs: 4, max_gates: 1 });
    expect(row("Max gates").getAttribute("data-stale")).toBe("true");
    expect(screen.getByRole("button", { name: "Look again" })).toBeDefined();
  });

  it("keeps what was typed when the answer says it is unreadable, and shows no placeholder", async () => {
    const { calls, client } = await show(
      json(200, { unreadable: true, settings: { ...saved, model: "•••", effort: "•••", max_runs: 4 } }),
      json(503, { error: "the secret store could not be read" }),
    );
    type("Model", "sonnet");
    type("Effort", "low");
    type("Runs at once", "4");
    fireEvent.click(screen.getByRole("button", { name: "Save 3 changes" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls.find((c) => c.method === "POST")?.body).toMatchObject({ model: "sonnet", effort: "low" });
    expect(shown("Model")).toBe("sonnet");
    expect(shown("Effort")).toBe("low");
    await waitFor(() => expect(calls.filter((c) => c.url === "/api/factory")).toHaveLength(2));
    await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
    expect(shown("Model")).toBe("sonnet");
    expect(shown("Effort")).toBe("low");
    const kept = (client.getQueryData(factoryKey) as { settings: FactorySettings }).settings;
    expect([kept.model, kept.effort, kept.max_runs]).toEqual(["sonnet", "low", 4]);
    expect(document.body.textContent).not.toContain("•••");
    expect(Array.from(document.querySelectorAll("input")).some((i) => i.value.includes("•••"))).toBe(false);
  });

  it("releases a field typed back to its saved value, so it follows the overview again", async () => {
    const { client } = await show();
    type("Runs at once", "5");
    type("Runs at once", "3");
    expect(bar()).toBeNull();
    await overviewChanges(client, { max_runs: 6 });
    expect(control("Runs at once").value).toBe("6");
    expect(bar()).toBeNull();
  });

  it("follows the overview after a save, with no bar for a field that was saved", async () => {
    const { client } = await show(json(200, { settings: { ...saved, max_runs: 5 } }), json(200, overview({ max_runs: 5 })));
    type("Runs at once", "5");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    await overviewChanges(client, { max_runs: 4 });
    expect(control("Runs at once").value).toBe("4");
    expect(bar()).toBeNull();
  });

  it("keeps an edit typed while the save is in flight, and does not mark it as changed elsewhere by the user's own save", async () => {
    let answer: (r: Response) => void = () => {};
    const pending = new Promise<Response>((resolve) => (answer = resolve));
    mockFetch(json(200, overview()));
    const fetchMock = globalThis.fetch as unknown as ReturnType<typeof vi.fn<(url: string, init?: RequestInit) => Promise<Response>>>;
    const first = fetchMock.getMockImplementation()!;
    fetchMock.mockImplementation(async (url: string, init?: RequestInit) => (init?.method === "POST" ? pending : first(url, init)));
    const view = await renderApp(<SettingsFactory {...pageProps()} />);
    await screen.findByLabelText("Runs at once");

    type("Runs at once", "5");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    type("Runs at once", "6");
    await act(async () => answer(json(200, { settings: { ...saved, max_runs: 5 } })));
    await act(async () => {
      view.client.setQueryData(factoryKey, overview({ max_runs: 5 }));
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(control("Runs at once").value).toBe("6");
    expect(bar()?.textContent).toContain("Runs at once 5 → 6");
    expect(row("Runs at once").getAttribute("data-stale")).toBeNull();
    expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
  });

  it("follows the overview as read again after a save, whatever the save answered", async () => {
    await show(json(200, { settings: { ...saved, max_runs: 5 } }), json(200, overview({ max_runs: 7 })));
    type("Runs at once", "5");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(control("Runs at once").value).toBe("7"));
    expect(bar()).toBeNull();
  });

  it("puts the model the save answered into the overview when the answer is readable", async () => {
    const { calls, client } = await show(json(200, { unreadable: false, settings: { ...saved, model: "sonnet-2" } }), json(503, { error: "the secret store could not be read" }));
    type("Model", "sonnet");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    await waitFor(() => expect(calls.filter((c) => c.url === "/api/factory")).toHaveLength(2));
    await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
    expect((client.getQueryData(factoryKey) as { settings: FactorySettings }).settings.model).toBe("sonnet-2");
    expect(shown("Model")).toBe("sonnet-2");
  });

  it("keeps an edit typed back to the old value while its save is in flight", async () => {
    let answer: (r: Response) => void = () => {};
    const pending = new Promise<Response>((resolve) => (answer = resolve));
    mockFetch(json(200, overview()));
    const fetchMock = globalThis.fetch as unknown as ReturnType<typeof vi.fn<(url: string, init?: RequestInit) => Promise<Response>>>;
    const first = fetchMock.getMockImplementation()!;
    fetchMock.mockImplementation(async (url: string, init?: RequestInit) => (init?.method === "POST" ? pending : first(url, init)));
    const view = await renderApp(<SettingsFactory {...pageProps()} />);
    await screen.findByLabelText("Runs at once");

    type("Runs at once", "4");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    type("Runs at once", "3");
    await act(async () => answer(json(200, { settings: { ...saved, max_runs: 4 } })));
    await act(async () => {
      view.client.setQueryData(factoryKey, overview({ max_runs: 4 }));
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(control("Runs at once").value).toBe("3");
    expect(bar()?.textContent).toContain("Runs at once 4 → 3");
  });

  it("drops a field typed back to its saved value when its save is refused, and keeps the other edit", async () => {
    const { answer, client } = await showHeld();
    type("Runs at once", "4");
    type("Max gates", "5");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    type("Runs at once", "3");
    await answer(json(409, { error: "the coordinator holds the settings" }));
    await waitFor(() => expect(bar()?.textContent).toContain("the coordinator holds the settings"));
    expect(bar()?.textContent).toContain("Gates at once 2 → 5");

    await overviewChanges(client, { max_runs: 6 });
    expect(control("Runs at once").value).toBe("6");
    expect(bar()?.textContent).not.toContain("Runs at once");
    expect(bar()?.textContent).toContain("Gates at once 2 → 5");
  });

  it("drops a field typed to the newest saved value when its save is refused, though it was typed before that value arrived", async () => {
    const { answer, client } = await showHeld();
    type("Runs at once", "4");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    type("Runs at once", "5");
    await overviewChanges(client, { max_runs: 5 });
    await answer(json(409, { error: "the coordinator holds the settings" }));

    await overviewChanges(client, { max_runs: 6 });
    expect(control("Runs at once").value).toBe("6");
    expect(bar()).toBeNull();
  });

  it("keeps a field typed back to the value it started from when its save is refused after the overview moved", async () => {
    const { answer, client } = await showHeld();
    type("Runs at once", "4");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    type("Runs at once", "3");
    await overviewChanges(client, { max_runs: 5 });
    await answer(json(409, { error: "the coordinator holds the settings" }));

    expect(control("Runs at once").value).toBe("3");
    expect(bar()?.textContent).toContain("Runs at once 5 → 3");
  });

  it("releases a number typed back as another form of its saved value, so it follows the overview again", async () => {
    const { client } = await show();
    type("Runs at once", "03");
    await overviewChanges(client, { max_runs: 6 });
    expect(control("Runs at once").value).toBe("6");
    expect(bar()).toBeNull();
  });

  it("drops a number typed as another form of the newest saved value when its save is refused", async () => {
    const { answer, client } = await showHeld();
    type("Runs at once", "4");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    type("Runs at once", "03");
    await answer(json(409, { error: "the coordinator holds the settings" }));

    await overviewChanges(client, { max_runs: 6 });
    expect(control("Runs at once").value).toBe("6");
    expect(bar()).toBeNull();
  });

  describe("known model and effort pickers", () => {
    it("says under Model which runs it drives and where manual sessions start", async () => {
      await show();
      expect(within(row("Model")).getByText("Factory runs build, review and gate on this model and effort. The Director always uses fable, at this effort. Manual sessions and schedules start with the defaults in Settings → AI accounts.")).toBeDefined();
    });

    it("picks the model from the known list, fable included, and the effort from a select", async () => {
      await show();
      expect(control("Model").tagName).toBe("BUTTON");
      fireEvent.click(control("Model"));
      const models = within(within(screen.getByTestId("model-picker-popover")).getByRole("group", { name: "Models" })).getAllByRole("button").map((b) => b.textContent);
      expect(models).toEqual(["opus", "sonnet", "haiku", "fable", "claude-opus-5-6", "claude-opus-5-5", "claude-sonnet-5-6", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-haiku-4-5-20251001", "claude-fable-5-2", "claude-fable-5-1"]);
      expect(control("Effort").tagName).toBe("SELECT");
      expect([...(control("Effort") as unknown as HTMLSelectElement).options].map((o) => o.value)).toEqual(["low", "medium", "high", "xhigh", "max"]);
    });

    it("saves the full id of a version picked from the list", async () => {
      const { calls } = await show(json(200, { settings: { ...saved, model: "claude-opus-5-5" } }), json(200, overview({ model: "claude-opus-5-5" })));
      fireEvent.click(control("Model"));
      fireEvent.click(within(screen.getByTestId("model-picker-popover")).getByRole("button", { name: "claude-opus-5-5" }));
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(calls.filter((c) => c.method === "POST")).toEqual([
        { url: "/api/factory/settings", method: "POST", body: { ...saved, model: "claude-opus-5-5", pool: "ignore" } },
      ]);
    });

    it("draws the Model chevron and the Effort arrow in the theme's muted token, as AI accounts and New session do", async () => {
      await show();
      const muted = (el: Element | null) => (el?.getAttribute("class") ?? "").split(" ");
      expect(muted(control("Model").querySelector("svg"))).toContain("text-(--set-muted)");
      expect(muted(control("Model").querySelector("svg"))).not.toContain("text-neutral-500");
      const arrow = control("Effort").nextElementSibling;
      expect(arrow?.tagName.toLowerCase()).toBe("svg");
      expect(muted(arrow)).toEqual(expect.arrayContaining(["-ml-6", "mr-2.5", "text-(--set-muted)"]));
      expect(muted(control("Effort").parentElement)).toContain("py-1");
    });

    it("opens a stored model outside the list as Custom with its name filled in", async () => {
      mockFetch(json(200, overview({ model: "claude-sonnet-5-5[1m]" })));
      await renderApp(<SettingsFactory {...pageProps()} />);
      await screen.findByLabelText("Runs at once");
      fireEvent.click(control("Model"));
      expect((within(screen.getByTestId("model-picker-popover")).getByRole("textbox", { name: "Custom model" }) as HTMLInputElement).value).toBe("claude-sonnet-5-5[1m]");
    });

    it("shows a stored effort outside the list as its own option, marked", async () => {
      mockFetch(json(200, overview({ effort: "hihg" })));
      await renderApp(<SettingsFactory {...pageProps()} />);
      await screen.findByLabelText("Runs at once");
      expect(shown("Effort")).toBe("hihg");
      expect(within(row("Effort")).getByRole("option", { name: "hihg (not a known effort)" })).toBeDefined();
    });

    it("lists a model change and an effort change as separate rows in the bar", async () => {
      await show();
      type("Model", "fable");
      type("Effort", "max");
      expect(within(bar()!).getByText("Model opus → fable")).toBeDefined();
      expect(within(bar()!).getByText("Effort high → max")).toBeDefined();
      expect(bar()?.textContent).toContain("2 changes");
    });
  });
});

describe("defaults", () => {
  const useDefault = (label: string) => screen.queryByRole("button", { name: `Use default for ${label}` });
  const helpOf = (label: string) => within(row(label)).getByText(/^Default: /).parentElement!.textContent!.trim();

  it("ends each field's help with its default, the claims switch reading Claiming", async () => {
    await show();
    const ends: [string, string][] = [
      ["Claim new issues", "Default: Claiming"],
      ["When the model pool is spent", "Default: Claim as usual"],
      ["Model", "Default: opus"],
      ["Effort", "Default: high"],
      ["Runs at once", "Default: 3"],
      ["Max gates", "Default: 2"],
      ["Poll seconds", "Default: 30"],
      ["Feedback seconds", "Default: 600"],
    ];
    for (const [label, end] of ends) expect(helpOf(label).endsWith(end), `${label}: ${helpOf(label)}`).toBe(true);
    expect(helpOf("Runs at once")).toBe("How many runs build at the same time. Default: 3");
  });

  it("offers Use default only beside a field whose value differs from its default", async () => {
    await show();
    expect(screen.getAllByRole("button", { name: /^Use default/ }).map((b) => b.getAttribute("aria-label"))).toEqual(["Use default for Feedback interval"]);
    expect(useDefault("Feedback interval")?.textContent).toBe("Use default");
    expect(useDefault("Runs at once")).toBeNull();
    type("Runs at once", "4");
    expect(useDefault("Runs at once")).not.toBeNull();
    type("Runs at once", "03");
    expect(useDefault("Runs at once")).toBeNull();
  });

  it("puts the default in the review bar as one change, and sends nothing until Save", async () => {
    const { calls } = await show(json(200, { settings: { ...saved, feedback_seconds: 600 } }), json(200, overview({ feedback_seconds: 600 })));
    fireEvent.click(useDefault("Feedback interval")!);
    expect(bar()?.textContent).toContain("1 change");
    expect(bar()?.textContent).toContain("Feedback interval 300 → 600");
    expect(row("Feedback seconds").getAttribute("data-changed")).toBe("true");
    expect(control("Feedback seconds").value).toBe("600");
    expect(useDefault("Feedback interval")).toBeNull();
    expect(calls.filter((c) => c.method === "POST")).toHaveLength(0);
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls.filter((c) => c.method === "POST").map((c) => c.body)).toEqual([{ ...saved, feedback_seconds: 600, pool: "ignore" }]);
  });

  it("turns claiming back on, puts back the pool, model and effort, each as one change", async () => {
    mockFetch(json(200, overview({ paused: true, pool: "defer_bulk", model: "sonnet", effort: "max" })));
    await renderApp(<SettingsFactory {...pageProps()} />);
    await screen.findByLabelText("Runs at once");
    fireEvent.click(useDefault("Claim new issues")!);
    expect(bar()?.textContent).toContain("1 change");
    expect(bar()?.textContent).toContain("Claim new issues off → on");
    fireEvent.click(useDefault("When the model pool is spent")!);
    fireEvent.click(useDefault("Model")!);
    fireEvent.click(useDefault("Effort")!);
    expect(bar()?.textContent).toContain("4 changes");
    expect(within(bar()!).getByText("Model sonnet → opus")).toBeDefined();
    expect(within(bar()!).getByText("Effort max → high")).toBeDefined();
    expect(bar()?.textContent).toContain("When the model pool is spent Hold back issues without priority:high → Claim as usual");
    expect(screen.queryAllByRole("button", { name: /^Use default/ }).map((b) => b.getAttribute("aria-label"))).toEqual(["Use default for Feedback interval"]);
  });
});

describe("SettingsFactory setting access", () => {
  const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
  const reason = `A factory setting can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`;

  async function behind(coordinator: number, over: Partial<FactorySettings> = {}) {
    const calls = mockFetch(json(200, overview(over)));
    const state = { ...emptyState, synced: true, protocol: 33, protocols: { [OTHER]: coordinator } };
    await renderApp(<SettingsFactory {...pageProps({ state, machines: [view(ME), view(OTHER, true)], here: ME })} />);
    await screen.findByLabelText("Runs at once");
    return calls;
  }

  it("disables Claim new issues and says why on its row when the acting coordinator is too old, and a click sends nothing", async () => {
    const calls = await behind(MIN_PROTOCOL - 1);
    const claim = screen.getByRole("switch", { name: "Claim new issues" }) as HTMLInputElement;
    expect(claim.matches(":disabled")).toBe(true);
    expect(within(claim.closest("[data-row]") as HTMLElement).getByText(reason)).toBeDefined();
    fireEvent.click(claim);
    expect(bar()).toBeNull();
    expect(calls.filter((c) => c.method === "POST")).toEqual([]);
  });

  it("disables the Codex controls too, and a change to one keeps no draft", async () => {
    open.builds = true;
    const calls = await behind(MIN_PROTOCOL - 1, { codex: { model: "gpt-5.6-sol", effort: "medium" } });
    for (const [label, value] of [["Codex model", "gpt-other"], ["Codex effort", "low"], ["Build agent", "claude"]] as const) {
      expect(control(label).matches(":disabled")).toBe(true);
      expect(within(row(label)).getByText(reason)).toBeDefined();
      type(label, value);
      expect(bar()).toBeNull();
    }
    expect(calls.filter((c) => c.method === "POST")).toEqual([]);
  });

  it("leaves Claim new issues editable when the acting coordinator speaks the factory's protocol", async () => {
    await behind(MIN_PROTOCOL);
    expect(screen.getByRole("switch", { name: "Claim new issues" }).matches(":disabled")).toBe(false);
    expect(screen.queryByText(reason)).toBeNull();
  });
});

describe("builds on Codex", () => {
  const HALF = "Choose a Codex model and an effort for builds.";
  const codex = { model: "gpt-5.6-sol", effort: "medium" };
  const claudeModelHelp = "Factory runs build, review and gate on this model and effort. The Director always uses fable, at this effort. Manual sessions and schedules start with the defaults in Settings → AI accounts.";
  const codexModelHelp = "Review and gate sessions run on this model and effort. Builds run on Codex, with the model and effort set for it. The Director always uses fable, at this effort. Manual sessions and schedules start with the defaults in Settings → AI accounts.";
  const codexEffortHelp = "The effort review and gate sessions start with. A build starts with the Codex effort.";
  const held: Record<string, MachineHeld> = { [ME]: { logins: [], skill: true, default: null, gateway: { key: true, management: false }, vims: null, agents: [{ provider: "codex", models: [{ model: "gpt-5.6-sol", efforts: ["low", "medium"] }] }] } };
  const maybe = (label: string) => screen.queryByLabelText(label);
  const posts = (calls: { method?: string; body?: unknown }[]) => calls.filter((c) => c.method === "POST");
  const save = () => act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));

  let client: QueryClient;

  async function showBuilds(over: Partial<FactorySettings>, answers: Response[] = [], reported: Record<string, MachineHeld> = {}) {
    const calls = mockFetch(json(200, overview(over)), ...answers);
    client = (await renderApp(<SettingsFactory {...pageProps({ state: { ...emptyState, synced: true, held: reported } })} />)).client as QueryClient;
    await screen.findByLabelText("Runs at once");
    return calls;
  }

  it("offers nothing and sends no codex while builds are shut, whether or not seats are open", async () => {
    open.seats = true;
    const calls = await showBuilds({ codex }, [json(200, { settings: { ...saved, max_runs: 4, codex } })], held);
    expect(maybe("Build agent")).toBeNull();
    expect(maybe("Codex model")).toBeNull();
    expect(maybe("Codex effort")).toBeNull();
    type("Runs at once", "4");
    await save();
    expect("codex" in (posts(calls)[0]!.body as object)).toBe(false);
  });

  it("keeps the Codex choice it read when a save with builds shut answers with it hidden", async () => {
    const calls = await showBuilds({ codex }, [
      json(200, { unreadable: true, settings: { ...saved, model: "•••", effort: "•••", max_runs: 4, codex: { model: "•••", effort: "•••" } } }),
      json(503, { error: "the secret store could not be read" }),
    ]);
    type("Runs at once", "4");
    await save();
    await waitFor(() => expect(bar()).toBeNull());
    await waitFor(() => expect(calls.filter((c) => c.url === "/api/factory")).toHaveLength(2));
    expect("codex" in (posts(calls)[0]!.body as object)).toBe(false);
    expect((client.getQueryData(factoryKey) as FactoryOverview).settings).toMatchObject({ max_runs: 4, codex });
    expect(document.body.textContent).not.toContain("•••");
  });

  it.each([false, true])("says under Model and Effort what a build starts with, with the switch open: %s", async (builds) => {
    open.builds = builds;
    await showBuilds({ codex });
    expect(row("Model").textContent).toContain(codexModelHelp);
    expect(row("Effort").textContent).toContain(codexEffortHelp);
  });

  it.each([false, true])("reads as today under Model and Effort with no codex, with the switch open: %s", async (builds) => {
    open.builds = builds;
    await showBuilds({});
    expect(row("Model").textContent).toContain(claudeModelHelp);
    expect(row("Effort").textContent).toContain("The effort a run's session starts with.");
  });

  describe("while builds are open", () => {
    beforeEach(() => {
      open.builds = true;
    });

    it("sends the Codex model and effort chosen, and leaves Claude's as they are", async () => {
      const calls = await showBuilds({}, [json(200, { settings: { ...saved, codex } }), json(200, overview({ codex }))], held);
      expect(control("Build agent").value).toBe("claude");
      expect(maybe("Codex model")).toBeNull();
      type("Build agent", "codex");
      type("Codex model", "gpt-5.6-sol");
      type("Codex effort", "medium");
      expect(shown("Model")).toBe("opus");
      expect(bar()!.textContent).toContain("Build agent Claude → Codex");
      expect(row("Model").textContent).toContain(claudeModelHelp);
      await save();
      expect(posts(calls)[0]!.body).toMatchObject({ model: "opus", effort: "high", codex });
      await waitFor(() => expect(bar()).toBeNull());
      expect(control("Codex model").value).toBe("gpt-5.6-sol");
      expect(row("Model").textContent).toContain(codexModelHelp);
    });

    it("sends null when a person puts builds back on Claude", async () => {
      const calls = await showBuilds({ codex }, [json(200, { settings: saved }), json(200, overview())], held);
      expect(control("Build agent").value).toBe("codex");
      type("Build agent", "claude");
      expect(maybe("Codex model")).toBeNull();
      await save();
      expect((posts(calls)[0]!.body as FactorySettings).codex).toBeNull();
      await waitFor(() => expect(bar()).toBeNull());
      expect(row("Model").textContent).toContain(claudeModelHelp);
    });

    it("marks an edited Codex model that changed elsewhere, and asks for a look before it posts", async () => {
      const calls = await showBuilds({ codex });
      type("Codex model", "gpt-mine");
      await overviewChanges(client, { codex: { ...codex, model: "gpt-theirs" } });
      expect(row("Codex model").getAttribute("data-stale")).toBe("true");
      expect(row("Codex model").textContent).toContain("This changed elsewhere, to gpt-theirs, since you edited it.");
      expect(control("Codex model").value).toBe("gpt-mine");
      fireEvent.click(screen.getByRole("button", { name: "Look again" }));
      await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
      expect(posts(calls)).toEqual([]);
      expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
    });

    it("sends no codex when builds were on Claude and nobody chose an agent", async () => {
      const calls = await showBuilds({}, [json(200, { settings: { ...saved, max_runs: 4 } })]);
      type("Runs at once", "4");
      await save();
      expect("codex" in (posts(calls)[0]!.body as object)).toBe(false);
    });

    it("keeps the Codex choice in a save of another field", async () => {
      const calls = await showBuilds({ codex }, [json(200, { settings: { ...saved, codex, max_runs: 4 } })]);
      type("Runs at once", "4");
      await save();
      expect(posts(calls)[0]!.body).toMatchObject({ max_runs: 4, codex });
    });

    it.each([
      ["no model", { "Codex effort": "low" }, "Codex model"],
      ["no effort", { "Codex model": "gpt-5.6-sol" }, "Codex effort"],
    ])("sends nothing with %s, and says so on the field that is missing", async (_, given, missing) => {
      const calls = await showBuilds({});
      type("Build agent", "codex");
      for (const [label, value] of Object.entries(given)) type(label, value);
      await save();
      expect(posts(calls)).toEqual([]);
      expect(row(missing).textContent).toContain(HALF);
    });

    it("puts the daemon's refusal of codex on the Codex model", async () => {
      await showBuilds({}, [json(400, { error: "This fleet cannot run Codex yet.", field: "codex" })]);
      type("Build agent", "codex");
      type("Codex model", "gpt-5.6-sol");
      type("Codex effort", "low");
      await save();
      expect(row("Codex model").textContent).toContain("This fleet cannot run Codex yet.");
    });

    it("offers the reported models and their efforts, or a typed model and every effort", async () => {
      await showBuilds({ codex }, [], held);
      const values = (label: string) => [...(control(label) as unknown as HTMLSelectElement).options].map((o) => o.value).filter((v) => v !== "");
      expect(values("Codex model")).toEqual(["gpt-5.6-sol"]);
      expect(values("Codex effort")).toEqual(["low", "medium"]);
    });

    it("takes a typed model and every effort when none is reported", async () => {
      await showBuilds({ codex });
      expect(control("Codex model").tagName).toBe("INPUT");
      expect([...(control("Codex effort") as unknown as HTMLSelectElement).options].map((o) => o.value).filter((v) => v !== "")).toEqual([...EFFORTS]);
    });
  });
});
