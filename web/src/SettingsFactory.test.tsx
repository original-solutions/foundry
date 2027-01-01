import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { QueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FactoryOverview, FactorySettings, FactoryStatus, FactoryWaiting, LiveRun } from "./api";
import { factoryKey } from "./factory";
import { ClaimBanner, type Slots } from "./FactoryDial";
import { emptyState, fleet, type MachineView } from "./fleet";
import { EFFORTS, MIN_PROTOCOL, POLL_SECONDS_MAX, POLL_SECONDS_MIN } from "./generated/limits";
import type { MachineHeld } from "./generated/wire";
import { relatedSettings, SettingsFactory } from "./SettingsFactory";
import { pickSetting } from "./settingSpots";
import { ME, OTHER, sample, settings, workspace } from "./test-fixtures";
import { fakeDaemon, json, mockFetch, pageProps, renderApp } from "./test-utils";

afterEach(() => {
  vi.unstubAllGlobals();
});

const saved: FactorySettings = { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "opus", effort: "high" };
const overview = (over: Partial<FactorySettings> = {}): FactoryOverview => ({ settings: { ...saved, ...over }, projects: [] });

const quiet: FactoryStatus = { project: "p1", pass: 4, holds: true, generation: 1, not_holding: null, idle: null, owner_ignored: false, ready: [], feedback_waiting: [], runs: [], held_up: [], gate_infra: [], finished: [], foreign: [], credential: null };

const run = (n: number, extra: Partial<LiveRun> = {}): LiveRun => ({ run: `acme__foundry__${n}__1`, title: `run ${n}`, step: "building", machine: ME, gate_retries_used: 0, minutes_used: 5, workspaces: [], sessions: [`s${n}`], holds_slot: true, holds_gate: false, relaunching: false, ...extra });
const waiting = (issue: number, blocked = false): FactoryWaiting => ({ issue, title: `issue ${issue}`, reason: "ready", run: null, ...(blocked && { blocked_by: [{ repo: "acme/foundry", number: 1 }] }) });
const busy = (runs: LiveRun[], ready: FactoryWaiting[] = []): FactoryStatus => ({ ...quiet, runs, ready });
const project = (status: FactoryStatus | null): FactoryOverview["projects"][number] => ({ id: "p1", name: "foundry", factory: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }, writer: ME, status });

const bar = () => screen.queryByRole("region", { name: "Unsaved changes" });
const control = (label: string) => screen.getAllByLabelText(label).find((el) => el.closest("[data-row]"))! as HTMLInputElement;
const row = (label: string) => control(label).closest("[data-row]") as HTMLElement;
const claim = () => screen.getByRole("switch", { name: "Claim new issues" }) as HTMLInputElement;
const banner = () => claim().closest("[data-land='paused']") as HTMLElement;
const panel = () => screen.getByRole("complementary", { name: "Right now" });
const fact = (label: string) => within(panel()).getByText(label).nextElementSibling as HTMLElement;
const segments = (label: string) => within(control(label)).getAllByRole("radio") as HTMLButtonElement[];
const shown = (label: string) => {
  const el = control(label);
  if (el.getAttribute("role") === "radiogroup") return segments(label).find((r) => r.getAttribute("aria-checked") === "true")?.textContent;
  return el.tagName === "BUTTON" ? el.textContent : el.value;
};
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
const type = (label: string, value: string) => {
  const el = control(label);
  if (el.getAttribute("role") === "radiogroup") return fireEvent.click(within(el).getByRole("radio", { name: value }));
  return el.tagName === "BUTTON" ? pickModel(el, value) : fireEvent.change(el, { target: { value } });
};

async function show(...answers: Response[]) {
  const calls = mockFetch(json(200, overview()), ...answers);
  const view = await renderApp(<SettingsFactory {...pageProps()} />);
  await screen.findByLabelText("Runs at once");
  return { calls, client: view.client as QueryClient };
}

async function showBusy(status: FactoryStatus, over: Partial<FactorySettings> = {}, live?: FactoryStatus) {
  mockFetch(json(200, { settings: { ...saved, ...over }, projects: [project(status)] } satisfies FactoryOverview));
  const state = { ...emptyState, synced: true, ...(live && { factory: { p1: live } }) };
  await renderApp(<SettingsFactory {...pageProps({ state })} />);
  await screen.findByLabelText("Runs at once");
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

describe("ClaimBanner", () => {
  it.each([
    [{ changed: false, stale: false }, null, null],
    [{ changed: true, stale: false }, "true", null],
    [{ changed: true, stale: true }, "true", "true"],
  ])("carries the marks every other row does for %o", (marks, changed, stale) => {
    render(<ClaimBanner id="claims" paused summary="0 of 3 runs going" {...marks} onChange={vi.fn()} />);
    const banner = document.querySelector('[data-land="paused"]')!;
    expect(banner.getAttribute("data-changed")).toBe(changed);
    expect(banner.getAttribute("data-moved")).toBe(stale);
    expect(banner.className.includes("border-l-amber-400")).toBe(marks.stale);
  });

  const slotBar = (slots: Slots) => {
    const { container } = render(<ClaimBanner id="claims" paused={false} summary="" slots={slots} changed={false} stale={false} onChange={vi.fn()} />);
    const bar = container.querySelector("[aria-hidden].h-1\\.5");
    return bar && [...bar.children].map((part) => [/bg-\(--set-(\w+)\)/.exec(part.className)![1], (part as HTMLElement).style.width]);
  };

  it("draws a cell a slot: building, in review, freeing up, then free", () => {
    expect(slotBar({ room: 6, runs: 4, building: 2, reviewing: 1, freeing: 1 })?.map(([tone]) => tone)).toEqual(["accent", "accent", "codex", "accent", "border", "border"]);
  });

  it("draws no more cells than there are slots, and no bar with none", () => {
    expect(slotBar({ room: 2, runs: 3, building: 1, reviewing: 2, freeing: 0 })?.map(([tone]) => tone)).toEqual(["accent", "codex"]);
    expect(slotBar({ room: 0, runs: 1, building: 1, reviewing: 0, freeing: 0 })).toBeNull();
  });

  it("draws one part a state, each as wide as its share, once the slots are too many for cells", () => {
    expect(slotBar({ room: 40, runs: 0, building: 0, reviewing: 0, freeing: 0 })).toHaveLength(40);
    expect(slotBar({ room: 1000, runs: 400, building: 250, reviewing: 100, freeing: 50 })).toEqual([
      ["accent", "25%"],
      ["codex", "10%"],
      ["accent", "5%"],
      ["border", "60%"],
    ]);
  });
});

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

  it("follows the settings with a read-only Status section, outside the review bar", async () => {
    await show();
    const status = await screen.findByRole("region", { name: "Status" });
    expect(within(status).getByText("No factory status yet.")).toBeDefined();
    expect(status.compareDocumentPosition(control("Runs at once")) & Node.DOCUMENT_POSITION_PRECEDING).toBeTruthy();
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

  it("puts each interval's unit inside its field", async () => {
    await show();
    expect(control("Poll seconds").closest("label")?.textContent).toBe("s");
    expect(control("Feedback minutes").closest("label")?.textContent).toBe("min");
  });

  it("says what the page is for, and groups its settings under Runs, When the model pool is spent and Timing", async () => {
    await show();
    expect(screen.getByText("How every machine runs work. Shared by the whole fleet, so a change here applies everywhere.")).toBeDefined();
    const group = (name: string) => screen.getByRole("region", { name });
    const labels = (name: string) => within(group(name)).getAllByText((_, el) => el?.matches("[data-row] > div:first-child > :first-child") ?? false).map((el) => el.textContent);
    expect(labels("Runs")).toEqual(["Model", "Effort", "Runs at once", "Gates at once"]);
    expect(within(group("Runs")).getByText("What each run starts with, and how many run at once")).toBeDefined();
    expect(labels("When the model pool is spent")).toEqual(["Hold back"]);
    expect(labels("Timing")).toEqual(["Look for issues every", "Check PRs for feedback every"]);
    expect(labels("Build agent")).toEqual(["Build agent"]);
  });

  it("opens with a green banner claiming new issues, its switch reading On, and a click turns it grey and Off and waits in the bar", async () => {
    await show();
    expect(claim().checked).toBe(true);
    expect(within(banner()).getByText("Claiming new issues")).toBeDefined();
    expect(within(banner()).getByText("On")).toBeDefined();
    expect(within(banner()).getByText("Active runs finish if turned off")).toBeDefined();
    expect(banner().className).toContain("outline-(--set-ok)/47");
    fireEvent.click(claim());
    expect(claim().checked).toBe(false);
    expect(within(banner()).getByText("Claiming new issues")).toBeDefined();
    expect(within(banner()).getByText("Off")).toBeDefined();
    expect(within(banner()).getAllByText("Active runs will finish.")).toHaveLength(2);
    expect(banner().className).toContain("outline-(--set-border)");
    expect(banner().getAttribute("data-changed")).toBe("true");
    expect(bar()?.textContent).toContain("Claim new issues on → off");
  });

  it("says under the banner's title how many runs go and gates check, and how often it looks for issues", async () => {
    await showBusy(busy([run(1), run(2, { holds_gate: true })]));
    expect(within(banner()).getByText("2 of 3 runs going · 1 of 2 gates checking · looks for issues every 30 s")).toBeDefined();
  });

  it("still says how often it looks for issues while claiming off waits in the bar", async () => {
    await showBusy(busy([run(1), run(2, { holds_gate: true })]));
    fireEvent.click(claim());
    expect(within(banner()).getByText("2 of 3 runs going · 1 of 2 gates checking · looks for issues every 30 s")).toBeDefined();
  });

  it("steps each number with its Lower and Raise buttons, and the step waits in the bar", async () => {
    await show();
    fireEvent.click(screen.getByRole("button", { name: "Raise Runs at once" }));
    expect(control("Runs at once").value).toBe("4");
    fireEvent.click(screen.getByRole("button", { name: "Lower Max gates" }));
    expect(control("Max gates").value).toBe("1");
    fireEvent.click(screen.getByRole("button", { name: "Lower Poll seconds" }));
    expect(control("Poll seconds").value).toBe("25");
    fireEvent.click(screen.getByRole("button", { name: "Raise Feedback minutes" }));
    expect(control("Feedback minutes").value).toBe("6");
    expect(bar()?.textContent).toContain("4 changes");
    expect(bar()?.textContent).toContain("Runs at once 3 → 4");
    expect(bar()?.textContent).toContain("Check PRs for feedback every 5 min → 6 min");
    fireEvent.click(screen.getByRole("button", { name: "Lower Runs at once" }));
    expect(bar()?.textContent).not.toContain("Runs at once");
  });

  it("draws under Runs at once and Gates at once a bar of the slots in use, filled against the number typed", async () => {
    await showBusy(busy([run(1), run(2, { holds_gate: true })]), { max_runs: 4 });
    const fill = (label: string) => row(label).querySelector<HTMLElement>("span[style]")?.style.width;
    expect(row("Runs at once").textContent).toContain("2 going now");
    expect(row("Gates at once").textContent).toContain("1 checking now");
    expect(fill("Runs at once")).toBe("50%");
    expect(fill("Gates at once")).toBe("50%");
    expect(fill("Poll seconds")).toBeUndefined();
    type("Runs at once", "8");
    expect(fill("Runs at once")).toBe("25%");
    type("Runs at once", "1");
    expect(fill("Runs at once")).toBe("100%");
  });

  it("says no run or gate starts while its number is 0", async () => {
    await show();
    expect(row("Runs at once").textContent).not.toContain("No run starts");
    type("Runs at once", "0");
    expect(row("Runs at once").textContent).toContain("No run starts while this is 0.");
    type("Max gates", "0");
    expect(row("Gates at once").textContent).toContain("No gate starts while this is 0.");
    type("Runs at once", "");
    expect(row("Runs at once").textContent).not.toContain("No run starts");
  });

  it("shows part minutes to two places, and sends them as whole seconds", async () => {
    const { calls } = await show(json(200, { settings: { ...saved, feedback_seconds: 80 } }), json(200, overview({ feedback_seconds: 80 })));
    expect(control("Feedback minutes").value).toBe("5");
    type("Feedback minutes", "1.33");
    expect(control("Feedback minutes").value).toBe("1.33");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls.find((c) => c.method === "POST")?.body).toMatchObject({ feedback_seconds: 80 });
    expect(control("Feedback minutes").value).toBe("1.33");
  });

  it("keeps every digit typed into a part minute, and shows the whole seconds once it is left", async () => {
    await show();
    for (const typed of ["1", "1.0", "1.05"]) {
      type("Feedback minutes", typed);
      expect(control("Feedback minutes").value).toBe(typed);
    }
    expect(within(bar()!).getByText("Check PRs for feedback every 5 min → 1.05 min")).toBeDefined();
    type("Feedback minutes", "2.0");
    fireEvent.blur(control("Feedback minutes"));
    expect(control("Feedback minutes").value).toBe("2");
  });

  it("edits Check PRs for feedback every in minutes, and sends it in seconds", async () => {
    const { calls } = await show(json(200, { settings: { ...saved, feedback_seconds: 600 } }), json(200, overview({ feedback_seconds: 600 })));
    expect(control("Feedback minutes").value).toBe("5");
    type("Feedback minutes", "10");
    expect(within(bar()!).getByText("Check PRs for feedback every 5 min → 10 min")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls.find((c) => c.method === "POST")?.body).toMatchObject({ feedback_seconds: 600 });
    expect(control("Feedback minutes").value).toBe("10");
  });

  it.each([
    ["Feedback minutes", "Check PRs for feedback every 5 min → empty"],
    ["Poll seconds", "Look for issues every 30 s → empty"],
  ])("lists a cleared %s as empty in the bar", async (name, line) => {
    await show();
    type(name, "");
    expect(within(bar()!).getByText(line)).toBeDefined();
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
    const steps = ["Runs at once", "Max gates", "Poll seconds", "Feedback minutes"].map((name) => {
      const field = screen.getByRole("spinbutton", { name }) as HTMLInputElement;
      return [name, field.min, field.step];
    });
    expect(steps).toEqual([
      ["Runs at once", "0", "1"],
      ["Max gates", "0", "1"],
      ["Poll seconds", "0", "5"],
      ["Feedback minutes", "0", "1"],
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
    expect(bar()?.textContent).toContain("Look for issues every 30 s → 5 s");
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
    ["Feedback minutes", "", "feedback_seconds", "the feedback interval is a whole number of seconds from 0 to 18446744073709551615"],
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
    it("loads a paused factory grey and Off, draws its track in the status tone, and turning it on sends paused false", async () => {
      const calls = mockFetch(json(200, overview({ paused: true })), json(200, { settings: saved }), json(200, overview()));
      await renderApp(<SettingsFactory {...pageProps()} />);
      await screen.findByLabelText("Runs at once");
      const track = () => claim().parentElement!.querySelector<HTMLElement>("[data-switch-track]")!;
      expect(claim().checked).toBe(false);
      expect(within(banner()).getByText("Claiming new issues")).toBeDefined();
      expect(within(banner()).getByText("Off")).toBeDefined();
      expect(track().hasAttribute("data-checked")).toBe(false);
      expect(track().className).toContain("bg-(--set-bg)");
      fireEvent.click(claim());
      expect(claim().checked).toBe(true);
      expect(track().hasAttribute("data-checked")).toBe(true);
      expect(track().className).toContain("bg-(--set-ok)/20");
      expect(within(banner()).getByText("Claiming new issues")).toBeDefined();
      expect(bar()?.textContent).toContain("Claim new issues off → on");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(calls.find((c) => c.method === "POST")?.body).toMatchObject({ paused: false });
    });
  });

  describe("the pool setting", () => {
    const POOL = "Hold back";
    const select = () => control(POOL) as unknown as HTMLSelectElement;

    it("offers Nothing and Issues without priority:high under When the model pool is spent, and reads settings that name no pool as Nothing", async () => {
      await show();
      expect(select().tagName).toBe("SELECT");
      expect(Array.from(select().options).map((o) => [o.value, o.textContent])).toEqual([
        ["ignore", "Nothing"],
        ["defer_bulk", "Issues without priority:high"],
      ]);
      expect(select().value).toBe("ignore");
      expect(within(screen.getByRole("region", { name: "When the model pool is spent" })).getByRole("combobox", { name: POOL })).toBe(select());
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
      expect(within(bar()!).getByText(`${POOL} Nothing → Issues without priority:high`)).toBeDefined();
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

    it("turns holding back off: Nothing joins the bar and Save sends ignore", async () => {
      const calls = mockFetch(json(200, overview({ pool: "defer_bulk" })), json(200, { settings: saved }), json(200, overview()));
      await renderApp(<SettingsFactory {...pageProps()} />);
      await screen.findByLabelText("Runs at once");
      fireEvent.change(select(), { target: { value: "ignore" } });
      expect(select().value).toBe("ignore");
      expect(within(bar()!).getByText(`${POOL} Issues without priority:high → Nothing`)).toBeDefined();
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

    it("puts Nothing back on Discard", async () => {
      await show();
      fireEvent.change(select(), { target: { value: "defer_bulk" } });
      fireEvent.click(screen.getByRole("button", { name: "Discard" }));
      expect(bar()).toBeNull();
      expect(select().value).toBe("ignore");
    });

    it("says in its help what holding back does, and that an unread pool holds nothing back", async () => {
      await show();
      expect(row(POOL).textContent).toContain("Leaves matching issues unclaimed while every account is cooling down, or none is enabled. A gateway that can't be read holds nothing back.");
    });

    it("shows a refusal from an acting coordinator too old for the pool setting beside Save, and keeps the change", async () => {
      const said = "studio cannot pass the pool setting on to laptop, the acting coordinator, which speaks protocol 15: the pool setting needs protocol 16";
      await show(json(409, { error: said }));
      fireEvent.change(select(), { target: { value: "defer_bulk" } });
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()!.querySelector("[data-beside='save']")?.textContent).toContain(said));
      expect(row(POOL).textContent).not.toContain(said);
      expect(select().value).toBe("defer_bulk");
      expect(bar()?.textContent).toContain(`${POOL} Nothing → Issues without priority:high`);
    });

    it("shows the daemon's refusal naming pool beside its field", async () => {
      const said = 'the pool setting is "ignore" or "defer_bulk"';
      await show(json(422, { error: said, field: "pool" }));
      fireEvent.change(select(), { target: { value: "defer_bulk" } });
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(row(POOL).textContent).toContain(said));
      expect(bar()?.textContent).toContain(`${POOL} Nothing → Issues without priority:high`);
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
    expect(row("Poll seconds").textContent).toContain(`From ${POLL_SECONDS_MIN} to ${POLL_SECONDS_MAX} seconds.`);
  });

  it("says why when the overview cannot be read, with no form and no Loading", async () => {
    mockFetch(json(500, { error: "the factory could not be read" }));
    await renderApp(<SettingsFactory {...pageProps()} />);
    expect((await screen.findByRole("alert")).textContent).toBe("Could not read the factory settings: the factory could not be read.");
    expect(screen.queryByText("Loading…")).toBeNull();
    expect(screen.queryByLabelText("Runs at once")).toBeNull();
  });

  it("says Loading… with no form, and reads every Right now fact as a dash, until the overview arrives", async () => {
    fakeDaemon({}, new Promise<Response>(() => {}));
    await renderApp(<SettingsFactory {...pageProps()} />);
    expect(await screen.findByText("Loading…")).toBeDefined();
    expect(screen.queryByLabelText("Runs at once")).toBeNull();
    expect(screen.queryByRole("switch", { name: "Claim new issues" })).toBeNull();
    expect(["Slots", "Building", "Gate", "Waiting"].map((label) => fact(label).textContent)).toEqual(["–", "–", "–", "–"]);
  });

  describe("Right now", () => {
    it("counts the slots held, the runs building with their average minutes, the gates of those allowed, and the waiting with the blocked", async () => {
      await showBusy(busy([run(1, { minutes_used: 40 }), run(2, { minutes_used: 60 }), run(3, { holds_slot: false, holds_gate: true })], [waiting(11), waiting(12), waiting(13, true)]), { max_runs: 4 });
      expect(fact("Slots").textContent).toBe("2/4");
      expect(fact("Building").textContent).toBe("2avg 50 min");
      expect(fact("Gate").textContent).toBe("1of 2 allowed");
      expect(fact("Waiting").textContent).toBe("2+1 blocked");
      expect(fact("Slots").firstElementChild?.className).not.toContain("text-(--set-warn)");
      const note = screen.getByText("Changes apply to the next run claimed. Runs already going keep the settings they started with.");
      expect(note.nextElementSibling?.textContent).toBe("The exception is a new model or effort: a run already going uses it for its next review or gate session, and a run on Claude also uses a new effort for its next build round.");
    });

    it("counts a run asked to stop as freeing up, apart from those building and their average", async () => {
      await showBusy(busy([run(1, { minutes_used: 40 }), run(2, { minutes_used: 200, stop_requested: true })]));
      expect(fact("Slots").textContent).toBe("2/31 freeing up");
      expect(fact("Building").textContent).toBe("1avg 40 min");
      expect(screen.getByText("1 building · 0 in review · 1 freeing up")).toBeDefined();
    });

    it("counts the slots the machines have room for when they have fewer than Runs at once", async () => {
      const limits = { max_sessions: 2, max_load_per_core: 2, min_free_disk: 0 };
      const given = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }], limits: { [ME]: limits } });
      mockFetch(json(200, { settings: saved, projects: [project(busy([run(1), run(2)]))] } satisfies FactoryOverview));
      await renderApp(<SettingsFactory {...pageProps({ state: { ...emptyState, synced: true, settings: given }, machines: fleet([], given) })} />);
      await screen.findByLabelText("Runs at once");
      expect(fact("Slots").textContent).toBe("2/2");
      expect(fact("Slots").firstElementChild?.className).toContain("text-(--set-warn)");
      expect(screen.getByText("2 of 2 slots busy")).toBeDefined();
    });

    it("counts the runs a paused machine still holds as slots, and no more of its room", async () => {
      const limits = { max_sessions: 2, max_load_per_core: 2, min_free_disk: 0 };
      const given = settings({
        machines: [
          { id: ME, name: "studio", address: "", key: "" },
          { id: OTHER, name: "laptop", address: "", key: "" },
        ],
        limits: { [ME]: limits, [OTHER]: limits },
        paused: [OTHER],
      });
      const runs = [run(1), run(2, { machine: OTHER })];
      mockFetch(json(200, { settings: { ...saved, max_runs: 9 }, projects: [project(busy(runs))] } satisfies FactoryOverview));
      await renderApp(<SettingsFactory {...pageProps({ state: { ...emptyState, synced: true, settings: given }, machines: fleet([], given).map((m) => ({ ...m, status: "online" as const })) })} />);
      await screen.findByLabelText("Runs at once");
      expect(fact("Slots").textContent).toBe("2/3");
      expect(fact("Slots").firstElementChild?.className).not.toContain("text-(--set-warn)");
    });

    it("is not amber while a machine has room, though another holds more runs than its lowered limit", async () => {
      const limits = (max_sessions: number) => ({ max_sessions, max_load_per_core: 2, min_free_disk: 0 });
      const given = settings({
        machines: [
          { id: ME, name: "studio", address: "", key: "" },
          { id: OTHER, name: "laptop", address: "", key: "" },
        ],
        limits: { [ME]: limits(2), [OTHER]: limits(1) },
      });
      const runs = [run(1), ...[2, 3, 4].map((n) => run(n, { machine: OTHER }))];
      mockFetch(json(200, { settings: { ...saved, max_runs: 9 }, projects: [project(busy(runs))] } satisfies FactoryOverview));
      await renderApp(<SettingsFactory {...pageProps({ state: { ...emptyState, synced: true, settings: given }, machines: fleet([], given).map((m) => ({ ...m, status: "online" as const })) })} />);
      await screen.findByLabelText("Runs at once");
      expect(fact("Slots").textContent).toBe("4/5");
      expect(fact("Slots").firstElementChild?.className).not.toContain("text-(--set-warn)");
    });

    it("counts Runs at once, not the machines' room, while a project can build on Vims", async () => {
      const limits = { max_sessions: 2, max_load_per_core: 2, min_free_disk: 0 };
      const given = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }], limits: { [ME]: limits }, project_host: { p1: { kind: "vims", on: true, paused: false, login: "", template: "t", gate_template: "" } } });
      mockFetch(json(200, { settings: saved, projects: [project(busy([run(1), run(2)]))] } satisfies FactoryOverview));
      await renderApp(<SettingsFactory {...pageProps({ state: { ...emptyState, synced: true, settings: given }, machines: fleet([], given) })} />);
      await screen.findByLabelText("Runs at once");
      expect(fact("Slots").textContent).toBe("2/3");
      expect(fact("Slots").firstElementChild?.className).not.toContain("text-(--set-warn)");
      expect(screen.getByText("2 of 3 slots busy")).toBeDefined();
    });

    it("marks Slots amber when every slot is taken, and gives no average or blocked count with none", async () => {
      await showBusy(busy([run(1, { holds_gate: true }), run(2, { holds_gate: true }), run(3, { holds_gate: true })]));
      expect(fact("Slots").textContent).toBe("3/3");
      expect(fact("Slots").firstElementChild?.className).toContain("text-(--set-warn)");
      expect(fact("Building").textContent).toBe("0");
      expect(fact("Waiting").textContent).toBe("0");
    });

    it("reads the live status over the one the overview held", async () => {
      await showBusy(quiet, {}, busy([run(1)]));
      expect(fact("Slots").textContent).toBe("1/3");
      expect(row("Runs at once").textContent).toContain("1 going now");
    });
  });

  describe("below a wide screen", () => {
    const narrow = (px: number) =>
      vi.stubGlobal("matchMedia", (media: string) => ({ matches: px >= (media.includes("rem") ? 16 : 1) * Number(/[\d.]+/.exec(media)![0]), media, addEventListener: () => {}, removeEventListener: () => {} }));
    const follows = (first: Element, next: Element) => !!(first.compareDocumentPosition(next) & Node.DOCUMENT_POSITION_FOLLOWING);
    const INTRO = "How every machine runs work. Shared by the whole fleet, so a change here applies everywhere.";
    const about = (name: string) => {
      const group = screen.getByRole("region", { name });
      return document.getElementById(group.getAttribute("aria-describedby")!)!;
    };

    it.each([390, 1024])("keeps one Related settings with both links at %i wide when the factory cannot be read", async (px) => {
      narrow(px);
      mockFetch(json(500, { error: "the factory could not be read" }));
      await renderApp(<SettingsFactory {...pageProps()} />);
      await screen.findByRole("alert");
      const related = screen.getByRole("region", { name: "Related settings" });
      expect(within(related).getAllByRole("link").map((a) => a.textContent)).toEqual(["Project overrides", "Machine limits"]);
    });

    it("puts the intro after Right now and each group's line after its rows on a phone", async () => {
      narrow(390);
      await show();
      const intro = screen.getByText(INTRO);
      expect(follows(panel(), intro)).toBe(true);
      expect(screen.getByRole("region", { name: "Factory" }).getAttribute("aria-describedby")).toBe(intro.id);
      expect(about("Runs").textContent).toBe("What each run starts with, and how many run at once");
      expect(follows(row("Gates at once"), about("Runs"))).toBe(true);
      expect(about("Build agent").textContent).toBe("The Director always uses fable.");
      expect(follows(row("Build agent"), about("Build agent"))).toBe(true);
    });

    it.each([390, 1024, 1440])("puts the unsaved changes after the page's last part at %i wide", async (px) => {
      narrow(px);
      await show();
      type("Gates at once", "4");
      expect(follows(screen.getByRole("region", { name: "Status" }), bar()!)).toBe(true);
      expect(follows(panel(), bar()!)).toBe(px < 1280);
    });
  });

  describe("Related settings", () => {
    const related = () => screen.getByRole("region", { name: "Related settings" });

    it("links to the projects and the machines, and to no Review Gate page while Settings has none", async () => {
      await show();
      const links = within(related()).getAllByRole("link");
      expect(links.map((a) => [a.textContent, a.getAttribute("href")])).toEqual([
        ["Project overrides", "/settings/projects"],
        ["Machine limits", "/settings/machines"],
      ]);
    });

    it("links to the Review Gate page once Settings has one", () => {
      expect(relatedSettings([{ category: "projects" }, { category: "machines" }, { category: "review-gate" }])).toEqual([
        { category: "projects", label: "Project overrides" },
        { category: "machines", label: "Machine limits" },
        { category: "review-gate", label: "Review Gate" },
      ]);
    });
  });

  it("keeps Build agent and then Status below the drawn settings", async () => {
    await show();
    const at = ["Timing", "Build agent", "Status"].map((name) => screen.getByRole("region", { name }));
    expect(at[0]!.compareDocumentPosition(at[1]!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(at[1]!.compareDocumentPosition(at[2]!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("says on a phone that matching issues wait only while Hold back holds some back", async () => {
    await show();
    const waits = () => screen.queryByText("Matching issues wait until an account is available.");
    expect(waits()).toBeNull();
    fireEvent.change(screen.getByRole("combobox", { name: "Hold back" }), { target: { value: "defer_bulk" } });
    expect(waits()).not.toBeNull();
    fireEvent.change(screen.getByRole("combobox", { name: "Hold back" }), { target: { value: "ignore" } });
    expect(waits()).toBeNull();
  });

  it("opens and closes a row's help on a phone from the button beside its label", async () => {
    await show();
    const help = within(row("Runs at once")).getByText("How many runs build at the same time across the fleet.");
    const about = screen.getByRole("button", { name: "About Runs at once" });
    expect(help.className).toContain("max-md:hidden");
    expect(about.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(about);
    expect(about.getAttribute("aria-expanded")).toBe("true");
    expect(help.className).not.toContain("max-md:hidden");
    fireEvent.click(about);
    expect(help.className).toContain("max-md:hidden");
    expect(bar()).toBeNull();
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
    expect(row("Runs at once").getAttribute("data-moved")).toBe("true");
    expect(control("Runs at once").value).toBe("5");
    expect(bar()?.textContent).toContain("Runs at once 4 → 5");

    fireEvent.click(screen.getByRole("button", { name: "Look again" }));
    await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
    expect(calls.filter((c) => c.method === "POST")).toHaveLength(0);

    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(calls.filter((c) => c.method === "POST")).toHaveLength(1));
    expect(calls.find((c) => c.method === "POST")?.body).toMatchObject({ max_runs: 5 });
  });

  it("says in the claims banner why a save of its switch was refused", async () => {
    await show(json(422, { error: "claims stay on", field: "paused" }));
    const banner = () => document.querySelector('[data-land="paused"]')!;
    fireEvent.click(within(banner() as HTMLElement).getByRole("switch"));
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(banner().textContent).toContain("claims stay on"));
  });

  it("does not mark a field that changed elsewhere while it was untouched", async () => {
    const { client } = await show();
    await overviewChanges(client, { max_runs: 4 });
    expect(row("Runs at once").getAttribute("data-moved")).toBeNull();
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
    expect(row("Runs at once").getAttribute("data-moved")).toBe("true");
    type("Runs at once", "6");
    expect(row("Runs at once").getAttribute("data-moved")).toBeNull();
    expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
  });

  it("asks again after a look when the field moves again, and the look lets the row stop being stale", async () => {
    const { calls, client } = await show(json(200, { settings: { ...saved, max_runs: 5 } }), json(200, overview({ max_runs: 5 })));
    type("Runs at once", "5");
    await overviewChanges(client, { max_runs: 4 });
    fireEvent.click(screen.getByRole("button", { name: "Look again" }));
    expect(row("Runs at once").getAttribute("data-moved")).toBeNull();
    expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();

    await overviewChanges(client, { max_runs: 7 });
    expect(row("Runs at once").getAttribute("data-moved")).toBe("true");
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
    expect(row("Max gates").getAttribute("data-moved")).toBe("true");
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
    expect(row("Runs at once").getAttribute("data-moved")).toBeNull();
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
    it("says under Model what a run starts with, and under Build agent that the Director always uses fable", async () => {
      await show();
      expect(within(row("Model")).getByText("The model a run's session starts with.")).toBeDefined();
      expect(within(screen.getByRole("region", { name: "Build agent" })).getByText(/The Director always uses fable\.$/)).toBeDefined();
    });

    it("picks the model from the known list, fable included, and the effort from one segment per effort", async () => {
      await show();
      expect(control("Model").tagName).toBe("BUTTON");
      fireEvent.click(control("Model"));
      const models = within(within(screen.getByTestId("model-picker-popover")).getByRole("group", { name: "Models" })).getAllByRole("button").map((b) => b.textContent);
      expect(models).toEqual(["opus", "sonnet", "haiku", "fable", "claude-opus-5-6", "claude-opus-5-5", "claude-sonnet-5-6", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-haiku-4-5-20251001", "claude-fable-5-2", "claude-fable-5-1"]);
      expect(control("Effort").getAttribute("role")).toBe("radiogroup");
      expect(segments("Effort").map((r) => [r.textContent, r.getAttribute("aria-checked")])).toEqual([
        ["low", "false"],
        ["medium", "false"],
        ["high", "true"],
        ["xhigh", "false"],
        ["max", "false"],
      ]);
      expect(segments("Effort").map((r) => r.tabIndex)).toEqual([-1, -1, 0, -1, -1]);
    });

    it("moves the effort with the arrow keys, wrapping at either end, and the move waits in the bar", async () => {
      await show();
      const press = (key: string) => fireEvent.keyDown(document.activeElement!, { key });
      segments("Effort")[2].focus();
      press("ArrowRight");
      expect(shown("Effort")).toBe("xhigh");
      expect(document.activeElement?.textContent).toBe("xhigh");
      press("ArrowDown");
      press("ArrowRight");
      expect(shown("Effort")).toBe("low");
      expect(document.activeElement?.textContent).toBe("low");
      press("ArrowLeft");
      expect(shown("Effort")).toBe("max");
      press("ArrowUp");
      expect(shown("Effort")).toBe("xhigh");
      expect(within(bar()!).getByText("Effort high → xhigh")).toBeDefined();
      press("Tab");
      expect(shown("Effort")).toBe("xhigh");
      press("Home");
      expect(shown("Effort")).toBe("low");
      press("End");
      expect(shown("Effort")).toBe("max");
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

    it("draws the Model chevron in the theme's muted token, as AI accounts and New session do", async () => {
      await show();
      const muted = (el: Element | null) => (el?.getAttribute("class") ?? "").split(" ");
      expect(muted(control("Model").querySelector("svg"))).toContain("text-(--set-muted)");
      expect(muted(control("Model").querySelector("svg"))).not.toContain("text-neutral-500");
    });

    it("opens a stored model outside the list as Custom with its name filled in", async () => {
      mockFetch(json(200, overview({ model: "claude-sonnet-5-5[1m]" })));
      await renderApp(<SettingsFactory {...pageProps()} />);
      await screen.findByLabelText("Runs at once");
      fireEvent.click(control("Model"));
      expect((within(screen.getByTestId("model-picker-popover")).getByRole("textbox", { name: "Custom model" }) as HTMLInputElement).value).toBe("claude-sonnet-5-5[1m]");
    });

    it("shows a stored effort outside the list as its own segment, after the known ones", async () => {
      mockFetch(json(200, overview({ effort: "hihg" })));
      await renderApp(<SettingsFactory {...pageProps()} />);
      await screen.findByLabelText("Runs at once");
      expect(shown("Effort")).toBe("hihg (not a known effort)");
      expect(segments("Effort").map((r) => r.textContent)).toEqual([...EFFORTS, "hihg (not a known effort)"]);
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
  it("offers no Use default and names no default, even for a field off its default", async () => {
    await show();
    expect(control("Feedback minutes").value).toBe("5");
    expect(screen.queryAllByRole("button", { name: /^Use default/ })).toEqual([]);
    expect(screen.getByRole("region", { name: "Timing" }).textContent).not.toContain("Default:");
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

  it("disables Claim new issues and says why once, under the banner, when the acting coordinator is too old, and a click sends nothing", async () => {
    const calls = await behind(MIN_PROTOCOL - 1);
    expect(claim().matches(":disabled")).toBe(true);
    expect(screen.getAllByText(reason)).toHaveLength(1);
    expect(banner().nextElementSibling?.textContent).toBe(reason);
    fireEvent.click(claim());
    expect(claim().checked).toBe(true);
    expect(bar()).toBeNull();
    expect(calls.filter((c) => c.method === "POST")).toEqual([]);
  });

  it("disables every other control too, and a change to one keeps no draft", async () => {
    const calls = await behind(MIN_PROTOCOL - 1, { codex: { model: "gpt-5.6-sol", effort: "medium" } });
    for (const name of ["Lower Runs at once", "Raise Max gates", "Raise Poll seconds", "Lower Feedback minutes"]) expect(screen.getByRole("button", { name }).matches(":disabled")).toBe(true);
    expect(segments("Effort").every((r) => r.matches(":disabled"))).toBe(true);
    expect((control("Model") as unknown as HTMLButtonElement).matches(":disabled")).toBe(true);
    for (const [label, value] of [["Codex model", "gpt-other"], ["Codex effort", "low"], ["Build agent", "claude"], ["Runs at once", "5"], ["Hold back", "defer_bulk"]] as const) {
      expect(control(label).matches(":disabled")).toBe(true);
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
  const claudeModelHelp = "The model a run's session starts with.";
  const codexModelHelp = "Review and gate sessions start with this model. Builds run on Codex, with the model and effort set for it.";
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

  it("says under Model and Effort what a build starts with", async () => {
    await showBuilds({ codex });
    expect(row("Model").textContent).toContain(codexModelHelp);
    expect(row("Effort").textContent).toContain(codexEffortHelp);
  });

  it("reads as today under Model and Effort with no codex", async () => {
    await showBuilds({});
    expect(row("Model").textContent).toContain(claudeModelHelp);
    expect(row("Effort").textContent).toContain("The effort a run's session starts with.");
  });

  describe("while builds are open", () => {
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
      expect(row("Codex model").getAttribute("data-moved")).toBe("true");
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

    it("keeps the Codex choice it read when a save answers with it hidden", async () => {
      const calls = await showBuilds({ codex }, [
        json(200, { unreadable: true, settings: { ...saved, model: "•••", effort: "•••", max_runs: 4, codex: { model: "•••", effort: "•••" } } }),
        json(503, { error: "the secret store could not be read" }),
      ]);
      type("Runs at once", "4");
      await save();
      await waitFor(() => expect(bar()).toBeNull());
      await waitFor(() => expect(calls.filter((c) => c.url === "/api/factory")).toHaveLength(2));
      expect((client.getQueryData(factoryKey) as FactoryOverview).settings).toMatchObject({ max_runs: 4, codex });
      expect(document.body.textContent).not.toContain("•••");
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
