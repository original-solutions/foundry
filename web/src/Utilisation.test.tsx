import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { focusManager } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RANGE_KEY, Utilisation } from "./Utilisation";
import { json, renderApp } from "./test-utils";
import { keepUsage, ticks, when, type UsagePoint } from "./usage";
import { browserZone } from "./scheduleApi";

const machines = [
  { id: "m1", name: "studio" },
  { id: "m2", name: "laptop" },
];

const point = (at: number, cpu: number): UsagePoint => ({ at, minutes: 60, cpu_mean: cpu, cpu_max: cpu + 10, memory_mean: 40, memory_max: 45 });
const body = (ats: number[]) => ({ bucket_seconds: 3600, from: 0, to: 4 * 3600, points: ats.map((at) => point(at, 20)) });

function stub(answer: (id: string, days: number) => Response | Promise<Response>) {
  const calls: { id: string; body: { days: number } }[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      const id = /\/api\/machines\/([^/]+)\/usage/.exec(url)?.[1];
      if (!id) return json(200, {});
      const sent = JSON.parse(init.body as string) as { days: number };
      calls.push({ id, body: sent });
      return answer(id, sent.days);
    }),
  );
  return calls;
}

const values = (row: HTMLElement) => [...row.querySelectorAll("[data-value]")].map((e) => e.textContent);
const fleetRow = () => screen.findByRole("row", { name: "Fleet" });

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("Utilisation", () => {
  it("says it leaves Vims sessions out", async () => {
    stub(() => json(200, body([0, 3600])));
    await renderApp(<Utilisation machines={machines} />);
    expect(screen.getByText("Sessions on Vims are not counted here: they run on Vims, not on these machines.")).toBeDefined();
  });

  it("gives each machine's name a tooltip, so a name its column cuts can still be read whole", async () => {
    stub(() => json(200, body([0, 3600])));
    await renderApp(<Utilisation machines={[{ id: "m1", name: "fm-machines-1 <b>a very long machine name</b>" }]} />);
    await fleetRow();
    const name = within(screen.getByRole("row", { name: "fm-machines-1 <b>a very long machine name</b>" })).getByRole("rowheader");
    expect(name.getAttribute("title")).toBe("fm-machines-1 <b>a very long machine name</b>");
  });

  it("shows 7 days pressed and asks for 7 days first", async () => {
    const calls = stub(() => json(200, body([0, 3600])));
    await renderApp(<Utilisation machines={machines} />);
    expect(screen.getByRole("button", { name: "7 days" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByRole("button", { name: "1 day" }).getAttribute("aria-pressed")).toBe("false");
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls.every((c) => c.body.days === 7)).toBe(true);
  });

  it("says it is loading until the answers arrive", async () => {
    stub(() => json(200, body([0])));
    await renderApp(<Utilisation machines={machines} />);
    expect(screen.getByText("Loading utilisation…")).toBeDefined();
    expect(values(await fleetRow())).toEqual(["20%", "20%", "40%"]);
    expect(screen.queryByText("Loading utilisation…")).toBeNull();
  });

  it("shows the utilisation kept from the last read at once, and says it is updating until the new read answers", async () => {
    keepUsage("m1", 7, body([0]), ["m1", "m2"]);
    keepUsage("m2", 7, body([0]), ["m1", "m2"]);
    const waiting: (() => void)[] = [];
    const fresh = { bucket_seconds: 3600, from: 0, to: 4 * 3600, points: [point(0, 50)] };
    stub(() => new Promise<Response>((done) => waiting.push(() => done(json(200, fresh)))));
    await renderApp(<Utilisation machines={machines} />);
    expect(screen.queryByText("Loading utilisation…")).toBeNull();
    expect(values(screen.getByRole("row", { name: "Fleet" }))).toEqual(["20%", "20%", "40%"]);
    expect(screen.getByText("Updating…")).toBeDefined();
    await waitFor(() => expect(waiting).toHaveLength(2));
    waiting.forEach((answer) => answer());
    await waitFor(() => expect(values(screen.getByRole("row", { name: "studio" }))).toEqual(["50%", "60%", "40%"]));
    await waitFor(() => expect(screen.queryByText("Updating…")).toBeNull());
  });

  it("keeps each answer, so the next visit shows it before its read answers", async () => {
    stub(() => json(200, body([0])));
    const { unmount } = await renderApp(<Utilisation machines={machines} />);
    await fleetRow();
    unmount();
    stub(() => new Promise<Response>(() => {}));
    await renderApp(<Utilisation machines={machines} />);
    expect(values(screen.getByRole("row", { name: "studio" }))).toEqual(["20%", "30%", "40%"]);
  });

  it("shows each machine's row as it answers, without waiting for the slowest", async () => {
    stub((id) => (id === "m2" ? new Promise<Response>(() => {}) : json(200, body([0]))));
    await renderApp(<Utilisation machines={machines} />);
    const studio = await screen.findByRole("row", { name: "studio" });
    expect(values(studio)).toEqual(["20%", "30%", "40%"]);
    expect(within(screen.getByRole("row", { name: "laptop" })).getByText("Loading…")).toBeDefined();
    expect(screen.queryByText("Loading utilisation…")).toBeNull();
  });

  it("opens on the range last chosen in this browser, and on 7 days when none or no known one was", async () => {
    const calls = stub(() => json(200, body([0])));
    const first = await renderApp(<Utilisation machines={machines} />);
    await fleetRow();
    fireEvent.click(screen.getByRole("button", { name: "1 day" }));
    await waitFor(() => expect(calls.filter((c) => c.body.days === 1)).toHaveLength(2));
    first.unmount();
    calls.length = 0;
    const second = await renderApp(<Utilisation machines={machines} />);
    expect(screen.getByRole("button", { name: "1 day" }).getAttribute("aria-pressed")).toBe("true");
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls.every((c) => c.body.days === 1)).toBe(true);
    second.unmount();
    localStorage.setItem(RANGE_KEY, "12");
    await renderApp(<Utilisation machines={machines} />);
    expect(screen.getByRole("button", { name: "7 days" }).getAttribute("aria-pressed")).toBe("true");
  });

  it("fetches every machine with 90 days when 90 days is chosen", async () => {
    const calls = stub(() => json(200, body([0])));
    await renderApp(<Utilisation machines={machines} />);
    await fleetRow();
    fireEvent.click(screen.getByRole("button", { name: "90 days" }));
    await waitFor(() => expect(calls.filter((c) => c.body.days === 90).map((c) => c.id).sort()).toEqual(["m1", "m2"]));
  });

  it("breaks a machine's line at a missing bucket", async () => {
    stub((id) => json(200, body(id === "m1" ? [0, 3600, 3 * 3600] : [0])));
    await renderApp(<Utilisation machines={machines} />);
    const row = await screen.findByRole("row", { name: "studio" });
    expect(row.querySelectorAll('polyline[data-series="cpu-mean"]')).toHaveLength(2);
    expect(row.querySelectorAll('polyline[data-series="cpu-mean"]')[1].getAttribute("points")).toBe("75.00,24.00 100.00,24.00");
    expect(values(row)).toEqual(["20%", "30%", "40%"]);
  });

  it("says an older Foundry cannot show its usage, and counts the machines that answered", async () => {
    stub((id) => (id === "m2" ? json(404, {}) : json(200, body([0]))));
    await renderApp(<Utilisation machines={machines} />);
    const row = await screen.findByRole("row", { name: "laptop" });
    expect(within(row).getByText("Runs an older Foundry. Update it to see its usage.")).toBeDefined();
    expect(screen.getByText("1 of 2 machines")).toBeDefined();
  });

  it("says the same for a carried call the owner does not carry", async () => {
    stub((id) => (id === "m2" ? json(400, { error: "the other machine does not take this request", reason: "not_carried" }) : json(200, body([0]))));
    await renderApp(<Utilisation machines={machines} />);
    const row = await screen.findByRole("row", { name: "laptop" });
    expect(within(row).getByText("Runs an older Foundry. Update it to see its usage.")).toBeDefined();
  });

  it("says the same for an owner too old to name a reason, which answers a 400 with its own sentence", async () => {
    stub((id) => (id === "m2" ? json(400, { error: "a carried call names a route that is not carried" }) : json(200, body([0]))));
    await renderApp(<Utilisation machines={machines} />);
    const row = await screen.findByRole("row", { name: "laptop" });
    expect(within(row).getByText("Runs an older Foundry. Update it to see its usage.")).toBeDefined();
  });

  it("reads the not_carried reason, not the sentence", async () => {
    stub((id) => (id === "m2" ? json(400, { error: "another sentence", reason: "not_carried" }) : json(200, body([0]))));
    await renderApp(<Utilisation machines={machines} />);
    const row = await screen.findByRole("row", { name: "laptop" });
    expect(within(row).getByText("Runs an older Foundry. Update it to see its usage.")).toBeDefined();
  });

  it("shows the message when a machine cannot be reached", async () => {
    stub((id) => (id === "m2" ? json(503, { error: "machine is offline" }) : json(200, body([0]))));
    await renderApp(<Utilisation machines={machines} />);
    const row = await screen.findByRole("row", { name: "laptop" });
    expect(within(row).getByText("Usage could not be loaded: machine is offline")).toBeDefined();
  });

  it("names each column, so no chart needs a legend", async () => {
    stub(() => json(200, body([0])));
    await renderApp(<Utilisation machines={machines} />);
    await fleetRow();
    expect(screen.getAllByRole("columnheader").map((h) => h.getAttribute("aria-label") ?? h.textContent)).toEqual(["Machine", "CPU", "CPU average", "CPU peak", "Memory", "Memory average"]);
  });

  it("shows the fleet's CPU average, busiest hour and memory average, and no count when all answered", async () => {
    stub((id) => json(200, { bucket_seconds: 3600, from: 0, to: 7200, points: [{ at: 0, minutes: 60, cpu_mean: id === "m1" ? 20 : 40, cpu_max: 90, memory_mean: 70, memory_max: 80 }] }));
    await renderApp(<Utilisation machines={machines} />);
    expect(values(await fleetRow())).toEqual(["30%", "30%", "70%"]);
    expect(screen.queryByText(/ of 2 machines/)).toBeNull();
  });

  it("charts CPU as its average under a band up to its peak, and memory on its own, each labelled with its low and high", async () => {
    stub(() => json(200, { bucket_seconds: 3600, from: 0, to: 7200, points: [point(0, 20), { ...point(3600, 50), memory_mean: 60 }] }));
    await renderApp(<Utilisation machines={machines} />);
    const row = await screen.findByRole("row", { name: "studio" });
    const [cpu, memory] = row.querySelectorAll("svg");
    expect(cpu.getAttribute("aria-label")).toBe("last 7 days: CPU average from 20% to 50%, peak from 30% to 60%");
    expect(memory.getAttribute("aria-label")).toBe("last 7 days: memory average from 40% to 60%");
    expect(cpu.querySelector('polyline[data-series="cpu-mean"]')!.getAttribute("points")).toBe("0.00,24.00 50.00,15.00");
    expect(cpu.querySelector('polygon[data-series="cpu-peak"]')!.getAttribute("points")).toBe("0.00,21.00 50.00,12.00 50.00,15.00 0.00,24.00");
    expect(memory.querySelector('polyline[data-series="memory-mean"]')!.getAttribute("points")).toBe("0.00,18.00 50.00,12.00");
    const fleet = screen.getByRole("row", { name: "Fleet" });
    expect([...fleet.querySelectorAll("svg")].map((s) => s.getAttribute("aria-label"))).toEqual(["last 7 days: CPU average from 20% to 50%", "last 7 days: memory average from 40% to 60%"]);
  });

  it("shows every row's values at the hour the pointer is over, with the hour in the head, until it leaves", async () => {
    stub((id) => json(200, { bucket_seconds: 3600, from: 0, to: 7200, points: id === "m1" ? [point(0, 20), { ...point(3600, 50), memory_mean: 60 }] : [point(0, 30)] }));
    await renderApp(<Utilisation machines={machines} />);
    const studio = await screen.findByRole("row", { name: "studio" });
    const chart = studio.querySelector<HTMLElement>("[data-chart]")!;
    vi.spyOn(chart, "getBoundingClientRect").mockReturnValue({ left: 100, width: 200, top: 0, height: 40, right: 300, bottom: 40, x: 100, y: 0, toJSON: () => ({}) });
    fireEvent.pointerMove(chart, { clientX: 220 });
    expect(values(studio)).toEqual(["50%", "60%", "60%"]);
    expect(values(screen.getByRole("row", { name: "laptop" }))).toEqual(["–", "–", "–"]);
    expect(values(screen.getByRole("row", { name: "Fleet" }))).toEqual(["50%", "–", "60%"]);
    expect(screen.getAllByRole("columnheader")[0].textContent).toBe(when(3600, 3600, browserZone()));
    expect(document.querySelectorAll('[data-crosshair="50.00"]')).toHaveLength(6);
    fireEvent.pointerLeave(chart);
    expect(values(studio)).toEqual(["35%", "60%", "50%"]);
    expect(screen.getAllByRole("columnheader")[0].textContent).toBe("Machine");
    expect(document.querySelectorAll("[data-crosshair]")).toHaveLength(0);
  });

  it("marks the time along the bottom", async () => {
    stub(() => json(200, body([0])));
    await renderApp(<Utilisation machines={machines} />);
    await fleetRow();
    const axis = screen.getByRole("row", { name: "Time" });
    const marks = [...axis.querySelectorAll("[data-axis]")].map((a) => [...a.children].map((t) => t.textContent));
    const labels = ticks(0, 4 * 3600, 7, browserZone()).map((t) => t.label);
    expect(marks).toEqual([labels, labels]);
    expect(axis.querySelectorAll("[data-axis] > .invisible")).toHaveLength(0);
  });

  it("says no machine's utilisation could be loaded when every machine fails", async () => {
    stub(() => json(503, { error: "machine is offline" }));
    await renderApp(<Utilisation machines={machines} />);
    const fleet = await fleetRow();
    expect(within(fleet).getByText("No utilisation could be loaded")).toBeDefined();
    expect(within(fleet).getByText("0 of 2 machines")).toBeDefined();
    expect(fleet.querySelector("svg")).toBeNull();
  });

  it("says a machine that answered with no points recorded none", async () => {
    stub((id) => json(200, body(id === "m2" ? [] : [0])));
    await renderApp(<Utilisation machines={machines} />);
    const row = await screen.findByRole("row", { name: "laptop" });
    expect(row.textContent).toBe("laptopNo utilisation recorded in this range");
    expect(row.querySelector("svg")).toBeNull();
    expect(values(screen.getByRole("row", { name: "Fleet" }))).toEqual(["20%", "20%", "40%"]);
  });

  it("shows the error of a read that fails without an answer, and counts that machine out", async () => {
    stub((id) => (id === "m2" ? Promise.reject(new TypeError("Failed to fetch")) : json(200, body([0]))));
    await renderApp(<Utilisation machines={machines} />);
    const row = await screen.findByRole("row", { name: "laptop" });
    expect(within(row).getByText(`Usage could not be loaded: Can't reach the daemon at ${location.host}. Check your connection, then try again.`)).toBeDefined();
    expect(screen.getByText("1 of 2 machines")).toBeDefined();
  });

  it("shows the daemon's message for another refusal", async () => {
    stub((id) => (id === "m2" ? json(400, { error: 'the body must be {"days": N}, N one of 1, 7, 30 or 90', reason: "bad_days" }) : json(200, body([0]))));
    await renderApp(<Utilisation machines={machines} />);
    const row = await screen.findByRole("row", { name: "laptop" });
    expect(within(row).getByText('Usage could not be loaded: the body must be {"days": N}, N one of 1, 7, 30 or 90')).toBeDefined();
  });

  it("lets a failed refresh win over the earlier answer", async () => {
    let n = 0;
    stub((id) => (id === "m2" && ++n > 1 ? json(503, { error: "machine is offline" }) : json(200, body([0]))));
    const { client } = await renderApp(<Utilisation machines={machines} />);
    await fleetRow();
    expect(screen.queryByText(/ of 2 machines/)).toBeNull();
    await client.refetchQueries({ queryKey: ["usage"] });
    const row = await screen.findByRole("row", { name: "laptop" });
    await waitFor(() => expect(within(row).getByText("Usage could not be loaded: machine is offline")).toBeDefined());
    expect(values(row)).toEqual([]);
    expect(screen.getByText("1 of 2 machines")).toBeDefined();
  });

  it("lets a failed read win over the answer kept in the browser", async () => {
    keepUsage("m1", 7, body([0]), ["m1", "m2"]);
    keepUsage("m2", 7, body([0]), ["m1", "m2"]);
    stub((id) => (id === "m2" ? json(503, { error: "machine is offline" }) : json(200, body([0]))));
    await renderApp(<Utilisation machines={machines} />);
    const row = screen.getByRole("row", { name: "laptop" });
    expect(values(row)).toEqual(["20%", "30%", "40%"]);
    await waitFor(() => expect(within(row).getByText("Usage could not be loaded: machine is offline")).toBeDefined());
    expect(values(row)).toEqual([]);
    expect(screen.getByText("1 of 2 machines")).toBeDefined();
  });

  it("reads every machine again after five minutes, and not when the window is focused", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const calls = stub(() => json(200, body([0])));
    await renderApp(<Utilisation machines={machines} />);
    await fleetRow();
    expect(calls).toHaveLength(2);
    focusManager.setFocused(false);
    focusManager.setFocused(true);
    await vi.advanceTimersByTimeAsync(1000);
    expect(calls).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(5 * 60_000);
    await waitFor(() => expect(calls.map((c) => c.id).sort()).toEqual(["m1", "m1", "m2", "m2"]));
  });
});

describe("Utilisation axis marks", () => {
  const five = ["0%", "25%", "50%", "75%", "100%"];
  const three = ["0%", "50%", "100%"];
  const byLength = (text: string) => 6 * text.length;
  const fixed = (text: string) => (text === "now" ? 18 : 60);
  let observers: (() => void)[] = [];

  afterEach(() => {
    vi.restoreAllMocks();
    observers = [];
  });

  function lay(sizes: { cpu: number; memory: number }, label: (text: string) => number) {
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(private changed: () => void) {}
        observe() {
          observers.push(this.changed);
        }
        unobserve() {}
        disconnect() {}
      },
    );
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const axis = [...document.querySelectorAll("[data-axis]")].indexOf(this);
      const width = axis === 0 ? sizes.cpu : axis === 1 ? sizes.memory : this.parentElement?.hasAttribute("data-axis") ? label(this.textContent ?? "") : 0;
      return { left: 0, top: 0, right: width, bottom: 0, x: 0, y: 0, width, height: 0, toJSON: () => ({}) } as DOMRect;
    });
    return sizes;
  }

  async function open(days: number) {
    localStorage.setItem(RANGE_KEY, String(days));
    stub(() => json(200, body([0])));
    await renderApp(<Utilisation machines={machines} />);
    await fleetRow();
  }

  const marks = () =>
    [...screen.getByRole("row", { name: "Time" }).querySelectorAll("[data-axis]")].map((a) =>
      [...a.children].map((t) => ({ label: t.textContent, left: (t as HTMLElement).style.left, shown: !t.classList.contains("invisible"), narrow: t.classList.contains("hidden") })),
    );
  const shown = () => marks().map((axis) => axis.filter((t) => t.shown).map((t) => t.left));

  it.each([1, 7, 30, 90])("shows all five marks on both axes on the %i-day range when every two neighbouring labels stay 8px apart, the quarter ones from a wide window up", async (days) => {
    lay({ cpu: 392, memory: 392 }, fixed);
    await open(days);
    const labels = ticks(0, 4 * 3600, days as 1 | 7 | 30 | 90, browserZone()).map((t) => t.label);
    for (const axis of marks()) {
      expect(axis.map((t) => t.label)).toEqual(labels);
      expect(axis.map((t) => t.left)).toEqual(five);
      expect(axis.map((t) => t.shown)).toEqual([true, true, true, true, true]);
      expect(axis.map((t) => t.narrow)).toEqual([false, true, false, true, false]);
    }
  });

  it.each([1, 7, 30, 90])("shows only the start, the middle and now on the %i-day range on an axis where two labels would come closer than 8px, CPU and memory alike", async (days) => {
    lay({ cpu: 391, memory: 300 }, fixed);
    await open(days);
    expect(shown()).toEqual([three, three]);
  });

  it.each([1, 7, 30, 90])("shows only the start and now on the %i-day range when even the middle label would come closer than 8px to them, as on a phone", async (days) => {
    lay({ cpu: 150, memory: 150 }, fixed);
    await open(days);
    expect(shown()).toEqual([["0%", "100%"], ["0%", "100%"]]);
  });

  it("shows only now on an axis too narrow even for the start and now to stay 8px apart", async () => {
    lay({ cpu: 150, memory: 70 }, fixed);
    await open(7);
    expect(shown()).toEqual([["0%", "100%"], ["100%"]]);
  });

  it("decides each axis by its own width", async () => {
    lay({ cpu: 520, memory: 391 }, fixed);
    await open(90);
    expect(shown()).toEqual([five, three]);
  });

  it("keeps the quarter marks of short labels on an axis too narrow for long ones", async () => {
    lay({ cpu: 212, memory: 212 }, byLength);
    await open(1);
    expect(shown()).toEqual([five, five]);
  });

  it.each([
    ["the middle label and the 75% one", (text: string, labels: string[]) => (text === labels[3] ? 200 : fixed(text))],
    ["the 75% label and now, which sits flush with the axis's right edge", (text: string) => (text === "now" ? 100 : fixed(text))],
  ])("hides the quarter marks when only %s come closer than 8px", async (_, label) => {
    const labels = ticks(0, 4 * 3600, 1, browserZone()).map((t) => t.label);
    lay({ cpu: 520, memory: 520 }, (text) => label(text, labels));
    await open(1);
    expect(shown()).toEqual([three, three]);
  });

  it("follows the range picked after the section opens, on the same axis", async () => {
    for (const days of [1, 7, 30] as const) machines.forEach((m) => keepUsage(m.id, days, body([0]), machines.map((n) => n.id)));
    lay({ cpu: 212, memory: 212 }, byLength);
    await open(7);
    const axis = screen.getByRole("row", { name: "Time" }).querySelector("[data-axis]");
    expect(shown()).toEqual([three, three]);
    fireEvent.click(screen.getByRole("button", { name: "1 day" }));
    await waitFor(() => expect(shown()).toEqual([five, five]));
    fireEvent.click(screen.getByRole("button", { name: "30 days" }));
    await waitFor(() => expect(shown()).toEqual([three, three]));
    expect(screen.getByRole("row", { name: "Time" }).querySelector("[data-axis]")).toBe(axis);
  });

  it("follows the axis as the window narrows and widens", async () => {
    const sizes = lay({ cpu: 392, memory: 392 }, fixed);
    await open(7);
    expect(shown()).toEqual([five, five]);
    sizes.memory = 391;
    act(() => observers.forEach((changed) => changed()));
    expect(shown()).toEqual([five, three]);
    sizes.memory = 392;
    act(() => observers.forEach((changed) => changed()));
    expect(shown()).toEqual([five, five]);
  });
});

describe("Utilisation with a machine that does not answer", () => {
  function hang(silent: (id: string, days: number) => boolean) {
    const signals: { id: string; days: number; signal: AbortSignal | undefined }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn((url: string, init: RequestInit = {}) => {
        const id = /\/api\/machines\/([^/]+)\/usage/.exec(url)?.[1];
        if (!id) return Promise.resolve(json(200, {}));
        const { days } = JSON.parse(init.body as string) as { days: number };
        signals.push({ id, days, signal: init.signal ?? undefined });
        if (!silent(id, days)) return Promise.resolve(json(200, body([0])));
        return new Promise<Response>((_answer, fail) => init.signal?.addEventListener("abort", () => fail(new DOMException("aborted", "AbortError"))));
      }),
    );
    return signals;
  }

  it("says no answer came in that machine's row after 30 seconds, and counts it out", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    hang((id) => id === "m2");
    await renderApp(<Utilisation machines={machines} />);
    await vi.advanceTimersByTimeAsync(29_000);
    const row = await screen.findByRole("row", { name: "laptop" });
    expect(within(row).getByText("Loading…")).toBeDefined();
    await vi.advanceTimersByTimeAsync(1_000);
    await waitFor(() => expect(within(row).getByText("Usage could not be loaded: no answer in 30 s")).toBeDefined());
    expect(screen.getByText("1 of 2 machines")).toBeDefined();
  });

  it("drops the reads of a range left behind and shows no error for them", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const signals = hang((_id, days) => days === 7);
    await renderApp(<Utilisation machines={machines} />);
    await waitFor(() => expect(signals.filter((s) => s.days === 7)).toHaveLength(2));
    fireEvent.click(screen.getByRole("button", { name: "30 days" }));
    await screen.findByRole("row", { name: "Fleet" });
    expect(signals.filter((s) => s.days === 7).every((s) => s.signal?.aborted)).toBe(true);
    await vi.advanceTimersByTimeAsync(31_000);
    expect(screen.queryByText(/Usage could not be loaded/)).toBeNull();
    expect(screen.queryByText(/ of 2 machines/)).toBeNull();
  });

  it("drops its reads when the section goes away", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const signals = hang(() => true);
    const { unmount } = await renderApp(<Utilisation machines={machines} />);
    await waitFor(() => expect(signals).toHaveLength(2));
    unmount();
    await waitFor(() => expect(signals.every((s) => s.signal?.aborted)).toBe(true));
  });
});
