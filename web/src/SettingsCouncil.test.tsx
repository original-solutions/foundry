import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FactoryOverview, FactorySettings } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { COUNCIL_SETTINGS_SINCE } from "./generated/limits";
import type { CouncilSettings } from "./generated/wire";
import { SettingsCouncil } from "./SettingsCouncil";
import { settingsToFind } from "./settingSpots";
import { settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp, type Reply } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const factory: FactorySettings = { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "sonnet", effort: "medium" };
const overview: FactoryOverview = { settings: factory, projects: [] };
const loaded: Reply = () => json(200, overview);
const loading: Reply = () => new Promise<Response>(() => {});

const LENSES = ["Correctness", "Shipping risk", "Intent"] as const;
type Lens = (typeof LENSES)[number];

const bar = () => screen.queryByRole("region", { name: "Unsaved changes" });
const seat = (lens: Lens) => screen.getByRole("region", { name: lens });
const model = (lens: Lens) => within(seat(lens)).getByLabelText("Model") as HTMLButtonElement;
const effort = (lens: Lens) => within(seat(lens)).getByLabelText("Effort") as HTMLSelectElement;
const row = (el: HTMLElement) => el.closest("[data-row]") as HTMLElement;
const chosen = (select: HTMLSelectElement) => select.options[select.selectedIndex]?.textContent;
const change = (label: string) => within(bar()!).getByRole("listitem", { name: label }).textContent;
const save = () => act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
const posted = (calls: { method: string; body: unknown }[]) => calls.filter((c) => c.method === "POST");
const popover = () => within(screen.getByTestId("model-picker-popover"));

const pickModel = (trigger: HTMLElement, value: string) => {
  fireEvent.click(trigger);
  fireEvent.click(within(popover().getByRole("group", { name: "Models" })).getByRole("button", { name: value }));
};

async function show(council: CouncilSettings | undefined, factoryReply: Reply = loaded, ...answers: Response[]) {
  const daemon = fakeDaemon({ "GET /api/factory": factoryReply }, ...answers);
  const state = { ...emptyState, synced: true, settings: settings(council ? { council } : {}) };
  const view = await renderApp(<SettingsCouncil {...pageProps({ state })} />);
  await screen.findByRole("heading", { name: "Council" });
  if (factoryReply === loaded) await waitFor(() => expect(model("Correctness").textContent).not.toBe("Factory's"));
  return { calls: daemon.calls, view };
}

describe("council", () => {
  describe("the page", () => {
    it("has the heading, the intro and one section per lens in order, each with a Model and an Effort row, and no bar before an edit", async () => {
      await show(undefined);
      expect(screen.getByText("Three read-only sessions review each pull request on their own, one per lens, and must all agree. A seat with no model or effort of its own uses Settings → Factory's.")).toBeDefined();
      expect(screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual([...LENSES]);
      expect(within(seat("Correctness")).getByText("Does the change work, and is it tested?")).toBeDefined();
      expect(within(seat("Shipping risk")).getByText("What breaks if it is wrong, and how hard is it to undo?")).toBeDefined();
      expect(within(seat("Intent")).getByText("Does the change do what the issue asked, and nothing else?")).toBeDefined();
      for (const lens of LENSES) {
        expect(model(lens).tagName).toBe("BUTTON");
        expect(effort(lens).tagName).toBe("SELECT");
      }
      expect(bar()).toBeNull();
    });

    it("shows an unset seat as Factory's model and effort in its controls and its default help, with no Use default", async () => {
      await show(undefined);
      for (const lens of LENSES) {
        expect(model(lens).textContent).toBe("Factory's (sonnet)");
        expect(effort(lens).value).toBe("");
        expect(chosen(effort(lens))).toBe("Factory's (medium)");
        expect(row(model(lens)).textContent).toContain("Default: Factory's model, sonnet");
        expect(row(effort(lens)).textContent).toContain("Default: Factory's effort, medium");
      }
      expect(screen.queryAllByRole("button", { name: /^Use default/ })).toEqual([]);
    });

    it("opens an unset seat's model picker with Factory's model marked", async () => {
      await show(undefined);
      fireEvent.click(model("Shipping risk"));
      const marked = within(popover().getByRole("group", { name: "Models" }))
        .getAllByRole("button")
        .filter((b) => b.getAttribute("aria-pressed") === "true")
        .map((b) => b.textContent);
      expect(marked).toEqual(["sonnet"]);
    });

    it("reads Factory's with no value in brackets while the factory settings load", async () => {
      await show(undefined, loading);
      expect(model("Intent").textContent).toBe("Factory's");
      expect(chosen(effort("Intent"))).toBe("Factory's");
      expect(row(model("Intent")).textContent).toContain("Default: Factory's model");
      expect(row(model("Intent")).textContent).not.toContain("Factory's model,");
      expect(row(effort("Intent")).textContent).toContain("Default: Factory's effort");
      expect(row(effort("Intent")).textContent).not.toContain("Factory's effort,");
    });

    it("shows each seat's own model and effort, with Use default beside each value the seat holds and no button that restores them all", async () => {
      await show({ correctness: { model: "opus", effort: "max" }, intent: { effort: "low" } });
      expect(model("Correctness").textContent).toBe("opus");
      expect(effort("Correctness").value).toBe("max");
      expect(model("Shipping risk").textContent).toBe("Factory's (sonnet)");
      expect(effort("Shipping risk").value).toBe("");
      expect(model("Intent").textContent).toBe("Factory's (sonnet)");
      expect(effort("Intent").value).toBe("low");
      expect([...effort("Correctness").options].map((o) => o.textContent)).toEqual(["Factory's (medium)", "low", "medium", "high", "xhigh", "max"]);
      expect(screen.getAllByRole("button", { name: /^Use default/ }).map((b) => b.getAttribute("aria-label"))).toEqual(["Use default for Correctness model", "Use default for Correctness effort", "Use default for Intent effort"]);
      expect(row(model("Correctness")).contains(screen.getByRole("button", { name: "Use default for Correctness model" }))).toBe(true);
      expect(screen.queryByRole("button", { name: /restore/i })).toBeNull();
    });

    it("opens a seat's picker with its own model marked", async () => {
      await show({ correctness: { model: "haiku" } });
      fireEvent.click(model("Correctness"));
      expect(within(popover().getByRole("group", { name: "Models" })).getByRole("button", { name: "haiku" }).getAttribute("aria-pressed")).toBe("true");
    });

    it("shows a stored effort outside the known ones as not a known effort", async () => {
      await show({ shipping_risk: { effort: "hihg" } });
      expect(effort("Shipping risk").value).toBe("hihg");
      expect(chosen(effort("Shipping risk"))).toBe("hihg (not a known effort)");
    });
  });

  describe("saving", () => {
    it("puts a picked model and effort in the bar, and Save posts the whole value and keeps the answer", async () => {
      const answer: CouncilSettings = { correctness: { model: "opus" }, shipping_risk: {}, intent: { effort: "xhigh" } };
      const { calls } = await show(undefined, loaded, json(200, { settings: answer }));
      pickModel(model("Correctness"), "opus");
      fireEvent.change(effort("Intent"), { target: { value: "xhigh" } });
      expect(model("Correctness").textContent).toBe("opus");
      expect(change("Correctness model")).toContain("Correctness model Factory's → opus");
      expect(change("Intent effort")).toContain("Intent effort Factory's → xhigh");
      await save();
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0]).toMatchObject({ url: "/api/council/settings", body: { correctness: { model: "opus" }, shipping_risk: {}, intent: { effort: "xhigh" } } });
      await waitFor(() => expect(bar()).toBeNull());
      expect(model("Correctness").textContent).toBe("opus");
      expect(effort("Intent").value).toBe("xhigh");
    });

    it("clears a seat's own value with Use default or Factory's effort, shows it as Factory's in the bar, and leaves it out of the post", async () => {
      const { calls } = await show({ correctness: { model: "opus", effort: "max" }, intent: { model: "fable" } }, loaded, json(200, { settings: { correctness: {}, shipping_risk: {}, intent: { model: "fable" } } }));
      fireEvent.click(screen.getByRole("button", { name: "Use default for Correctness model" }));
      expect(model("Correctness").textContent).toBe("Factory's (sonnet)");
      expect(change("Correctness model")).toContain("Correctness model opus → Factory's");
      fireEvent.change(effort("Correctness"), { target: { value: "" } });
      expect(change("Correctness effort")).toContain("Correctness effort max → Factory's");
      expect(screen.queryByRole("button", { name: "Use default for Correctness model" })).toBeNull();
      await save();
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ correctness: {}, shipping_risk: {}, intent: { model: "fable" } });
    });

    it("shows a refusal naming shipping_risk_effort on that row and keeps the edit in the bar", async () => {
      const message = "effort is one of low, medium, high, xhigh or max";
      await show(undefined, loaded, json(422, { error: message, field: "shipping_risk_effort" }));
      fireEvent.change(effort("Shipping risk"), { target: { value: "low" } });
      await save();
      const said = await screen.findAllByText(message);
      expect(said.some((el) => row(effort("Shipping risk")).contains(el))).toBe(true);
      expect(said.some((el) => row(model("Shipping risk")).contains(el))).toBe(false);
      expect(bar()).not.toBeNull();
    });

    it("shows a refusal naming no seat field on the bar", async () => {
      const message = "the council settings are sent whole; this edit leaves out intent";
      await show(undefined, loaded, json(422, { error: message }));
      fireEvent.change(effort("Intent"), { target: { value: "low" } });
      await save();
      const said = await screen.findAllByText(message);
      expect(said.some((el) => bar()!.contains(el))).toBe(true);
      expect(said.some((el) => row(effort("Intent")).contains(el))).toBe(false);
    });

    it("discards an edit back to the saved seat", async () => {
      await show({ intent: { model: "opus" } });
      pickModel(model("Intent"), "haiku");
      fireEvent.click(within(bar()!).getByRole("button", { name: "Discard" }));
      expect(bar()).toBeNull();
      expect(model("Intent").textContent).toBe("opus");
    });
  });

  describe("changed elsewhere", () => {
    let setCouncil: (next: { seq: number; council: CouncilSettings }) => void = () => {};
    function Harness({ start }: { start: CouncilSettings }) {
      const [held, set] = useState({ seq: 1, council: start });
      useEffect(() => {
        setCouncil = set;
      }, []);
      const state = { ...emptyState, synced: true, settings: settings({ seq: held.seq, council: held.council }) };
      return <SettingsCouncil {...pageProps({ state })} />;
    }

    async function hold(start: CouncilSettings, ...answers: Response[]) {
      const daemon = fakeDaemon({ "GET /api/factory": loaded }, ...answers);
      await renderApp(<Harness start={start} />);
      await screen.findByRole("heading", { name: "Council" });
      await waitFor(() => expect(model("Correctness").textContent).not.toBe("Factory's"));
      return daemon.calls;
    }

    const incoming = (seq: number, council: CouncilSettings) => act(() => setCouncil({ seq, council }));

    it("marks an edited seat that changed elsewhere, and asks for a look before it posts", async () => {
      const calls = await hold({}, json(200, { settings: { correctness: { model: "opus" }, shipping_risk: {}, intent: {} } }));
      pickModel(model("Correctness"), "opus");
      await incoming(2, { correctness: { model: "haiku" } });
      expect(row(model("Correctness")).getAttribute("data-stale")).toBe("true");
      expect(row(model("Correctness")).textContent).toContain("This changed elsewhere, to haiku, since you edited it.");
      expect(model("Correctness").textContent).toBe("opus");
      expect(change("Correctness model")).toContain("Correctness model haiku → opus");
      expect(within(bar()!).queryByRole("button", { name: /^Save/ })).toBeNull();
      fireEvent.click(within(bar()!).getByRole("button", { name: "Look again" }));
      await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
      expect(posted(calls)).toEqual([]);
      await save();
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ correctness: { model: "opus" }, shipping_risk: {}, intent: {} });
    });

    it("lets an untouched seat follow a change made elsewhere, unmarked, and posts its new value", async () => {
      const calls = await hold({}, json(200, { settings: { correctness: { model: "opus" }, shipping_risk: {}, intent: { model: "fable", effort: "low" } } }));
      pickModel(model("Correctness"), "opus");
      await incoming(2, { intent: { model: "fable", effort: "low" } });
      expect(row(model("Intent")).getAttribute("data-stale")).toBeNull();
      expect(row(effort("Intent")).getAttribute("data-stale")).toBeNull();
      expect(model("Intent").textContent).toBe("fable");
      expect(effort("Intent").value).toBe("low");
      expect(bar()!.textContent).not.toContain("Intent");
      await save();
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ correctness: { model: "opus" }, shipping_risk: {}, intent: { model: "fable", effort: "low" } });
    });
  });

  describe("one vendor", () => {
    const note = "One vendor: these seats can share blind spots.";

    it("warns that the seats can share blind spots when every seat takes Factory's model", async () => {
      await show(undefined);
      expect(screen.getByText(note)).toBeDefined();
    });

    it("warns too when each seat has its own model, since every model runs through Claude Code today", async () => {
      await show({ correctness: { model: "opus" }, shipping_risk: { model: "haiku" }, intent: { model: "fable" } });
      expect(screen.getByText(note)).toBeDefined();
    });
  });

  describe("council setting access", () => {
    const PEER = "machine-2";
    const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
    const reason = `A council setting can be edited once the acting coordinator speaks protocol ${COUNCIL_SETTINGS_SINCE}`;

    async function behind(coordinator: number, council?: CouncilSettings) {
      const calls = fakeDaemon({ "GET /api/factory": loaded }).calls;
      const state = { ...emptyState, synced: true, settings: settings(council ? { council } : {}), protocol: COUNCIL_SETTINGS_SINCE, protocols: { [PEER]: coordinator } };
      await renderApp(<SettingsCouncil {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />);
      await screen.findByRole("heading", { name: "Council" });
      return calls;
    }

    it("disables every control and says why on each row when the acting coordinator is too old, and an edit keeps no draft", async () => {
      const calls = await behind(COUNCIL_SETTINGS_SINCE - 1, { correctness: { model: "opus" } });
      for (const lens of LENSES) {
        expect(model(lens).matches(":disabled")).toBe(true);
        expect(effort(lens).matches(":disabled")).toBe(true);
        expect(within(row(model(lens))).getByText(reason)).toBeDefined();
        expect(within(row(effort(lens))).getByText(reason)).toBeDefined();
      }
      expect(screen.getByRole("button", { name: "Use default for Correctness model" }).matches(":disabled")).toBe(true);
      fireEvent.change(effort("Intent"), { target: { value: "low" } });
      fireEvent.click(screen.getByRole("button", { name: "Use default for Correctness model" }));
      expect(bar()).toBeNull();
      expect(posted(calls)).toEqual([]);
    });

    it("leaves the controls editable when the acting coordinator speaks the council's protocol", async () => {
      await behind(COUNCIL_SETTINGS_SINCE);
      expect(model("Correctness").matches(":disabled")).toBe(false);
      expect(effort("Correctness").matches(":disabled")).toBe(false);
      expect(screen.queryByText(reason)).toBeNull();
    });
  });

  describe("landing from the jump palette", () => {
    const scrollIntoView = Element.prototype.scrollIntoView;
    const animate = Element.prototype.animate;
    afterEach(() => {
      Element.prototype.scrollIntoView = scrollIntoView;
      Element.prototype.animate = animate;
    });

    async function open(href: string) {
      fakeDaemon({ "GET /api/factory": loaded });
      const state = { ...emptyState, synced: true, settings: settings() };
      const view = await renderApp(<SettingsCouncil {...pageProps({ state })} />, href);
      await screen.findByRole("heading", { name: "Council" });
      return view;
    }

    const controlFor: Record<string, () => HTMLElement> = {
      correctness_model: () => model("Correctness"),
      correctness_effort: () => effort("Correctness"),
      shipping_risk_model: () => model("Shipping risk"),
      shipping_risk_effort: () => effort("Shipping risk"),
      intent_model: () => model("Intent"),
      intent_effort: () => effort("Intent"),
    };

    it("lands on each council field the jump palette finds, with its control focused", async () => {
      const found = settingsToFind({ machines: [], notify: { cards: true, desktop: false, away: true }, desktop: "ask", theme: "dark" }).filter((s) => s.where === "Council");
      expect(found.map((s) => s.href.split("#")[1])).toEqual(Object.keys(controlFor));
      for (const setting of found) {
        const view = await open(setting.href);
        const control = controlFor[setting.href.split("#")[1]]();
        await waitFor(() => expect(document.activeElement).toBe(control));
        view.unmount();
      }
    });

    it("scrolls the Intent model row into view and lights it once", async () => {
      const scrolled = vi.fn();
      const lit = vi.fn();
      Element.prototype.scrollIntoView = scrolled;
      Element.prototype.animate = lit;
      await open("/settings/council#intent_model");
      await waitFor(() => expect(document.activeElement).toBe(model("Intent")));
      const target = row(model("Intent"));
      expect(scrolled.mock.contexts).toEqual([target]);
      expect(lit.mock.contexts).toEqual([target]);
    });
  });
});
