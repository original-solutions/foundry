import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FactoryOverview, FactorySettings } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { COUNCIL_SETTINGS_SINCE, EFFORTS } from "./generated/limits";
import type { AgentHeldModel, CouncilSettings, MachineHeld } from "./generated/wire";
import { SettingsCouncil } from "./SettingsCouncil";
import { settingsToFind } from "./settingSpots";
import { ME, OTHER, settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp, type Reply } from "./test-utils";

const seatsOn = vi.hoisted(() => ({ antigravity: false }));

vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  get ANTIGRAVITY_SEATS_OPEN() {
    return seatsOn.antigravity;
  },
}));

afterEach(() => {
  vi.unstubAllGlobals();
  seatsOn.antigravity = false;
});

const factory: FactorySettings = { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "sonnet", effort: "medium" };
const overview: FactoryOverview = { settings: factory, projects: [] };
const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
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
      expect(screen.getByText("Read-only sessions review each pull request on their own, one per seat, and must all agree. A seat with no model or effort of its own uses Settings → Factory's.")).toBeDefined();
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
      expect(row(model("Correctness")).getAttribute("data-moved")).toBe("true");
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
      expect(row(model("Intent")).getAttribute("data-moved")).toBeNull();
      expect(row(effort("Intent")).getAttribute("data-moved")).toBeNull();
      expect(model("Intent").textContent).toBe("fable");
      expect(effort("Intent").value).toBe("low");
      expect(bar()!.textContent).not.toContain("Intent");
      await save();
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ correctness: { model: "opus" }, shipping_risk: {}, intent: { model: "fable", effort: "low" } });
    });

    it("marks an edited Codex model that changed elsewhere, and asks for a look before it posts", async () => {
      const calls = await hold({ intent: { codex: { model: "gpt-5.6-sol", effort: "high" } } });
      const codexModel = () => within(seat("Intent")).getByLabelText("Codex model") as HTMLInputElement;
      fireEvent.change(codexModel(), { target: { value: "gpt-mine" } });
      await incoming(2, { intent: { codex: { model: "gpt-theirs", effort: "high" } } });
      expect(row(codexModel()).getAttribute("data-moved")).toBe("true");
      expect(row(codexModel()).textContent).toContain("This changed elsewhere, to gpt-theirs, since you edited it.");
      expect(codexModel().value).toBe("gpt-mine");
      fireEvent.click(within(bar()!).getByRole("button", { name: "Look again" }));
      await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
      expect(posted(calls)).toEqual([]);
      expect(within(bar()!).getByRole("button", { name: "Save 1 change" })).toBeDefined();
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

    it("disables a seat's Codex controls too, and a change to one keeps no draft", async () => {
      const calls = await behind(COUNCIL_SETTINGS_SINCE - 1, { intent: { codex: { model: "gpt-5.6-sol", effort: "high" } } });
      for (const [label, value] of [["Codex model", "gpt-other"], ["Codex effort", "low"], ["Agent", "claude"]]) {
        const control = within(seat("Intent")).getByLabelText(label!);
        expect(control.matches(":disabled")).toBe(true);
        expect(within(row(control)).getByText(reason)).toBeDefined();
        fireEvent.change(control, { target: { value } });
        expect(bar()).toBeNull();
      }
      expect(posted(calls)).toEqual([]);
    });

    it("leaves the controls editable when the acting coordinator speaks the council's protocol", async () => {
      await behind(COUNCIL_SETTINGS_SINCE);
      expect(model("Correctness").matches(":disabled")).toBe(false);
      expect(effort("Correctness").matches(":disabled")).toBe(false);
      expect(screen.queryByText(reason)).toBeNull();
    });

    describe("a coordinator change before Save", () => {
      const THREE: CouncilSettings = { seats: [{ lens: "correctness" }, { lens: "shipping_risk" }, { lens: "intent" }] };

      async function acting(council: CouncilSettings, ...answers: (Response | Promise<Response>)[]) {
        const { calls } = fakeDaemon({ "GET /api/factory": loading }, ...answers);
        let set: (speaks: number) => void = () => {};
        function Page() {
          const [speaks, setSpeaks] = useState(COUNCIL_SETTINGS_SINCE);
          useEffect(() => {
            set = setSpeaks;
          }, []);
          const [held] = useState(() => settings({ council }));
          const state = { ...emptyState, synced: true, settings: held, protocol: COUNCIL_SETTINGS_SINCE, protocols: { [PEER]: speaks } };
          return <SettingsCouncil {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />;
        }
        await renderApp(<Page />);
        await screen.findByRole("heading", { name: "Council" });
        return { calls, speaks: (speaks: number) => act(async () => set(speaks)) };
      }

      it("keeps a changed list but cannot save it while the coordinator is too old, and saves it once when support is back", async () => {
        const edited: CouncilSettings = { seats: [{ lens: "correctness" }, { lens: "intent", effort: "low" }] };
        const { calls, speaks } = await acting(THREE, json(200, { settings: edited }));
        fireEvent.change(effort("Intent"), { target: { value: "low" } });
        fireEvent.click(within(seat("Shipping risk")).getByRole("button", { name: /Remove/ }));
        await speaks(COUNCIL_SETTINGS_SINCE - 1);
        expect(effort("Intent").value).toBe("low");
        expect(effort("Intent").matches(":disabled")).toBe(true);
        expect(within(bar()!).getByText(reason)).toBeDefined();
        await save();
        expect(posted(calls)).toEqual([]);

        await speaks(COUNCIL_SETTINGS_SINCE);
        expect(screen.queryByText(reason)).toBeNull();
        await save();
        await waitFor(() => expect(bar()).toBeNull());
        expect(posted(calls).map((c) => c.body)).toEqual([edited]);
      });

      it("holds the list still while a changed list is being saved, and opens it again when that is refused", async () => {
        let answer: (response: Response) => void = () => {};
        await acting(THREE, new Promise<Response>((resolve) => (answer = resolve)));
        fireEvent.click(within(seat("Shipping risk")).getByRole("button", { name: /Remove/ }));
        await save();
        expect(effort("Intent").matches(":disabled")).toBe(true);
        await act(async () => answer(json(500, { error: "the disk is full" })));
        expect(effort("Intent").matches(":disabled")).toBe(false);
        expect(within(bar()!).getByRole("alert").textContent).toContain("the disk is full");
        expect(screen.queryByRole("region", { name: "Shipping risk" })).toBeNull();
      });

      it("discards a changed list while locked and sends nothing", async () => {
        const { calls, speaks } = await acting(THREE);
        fireEvent.click(within(seat("Shipping risk")).getByRole("button", { name: /Remove/ }));
        expect(screen.queryByRole("region", { name: "Shipping risk" })).toBeNull();
        await speaks(COUNCIL_SETTINGS_SINCE - 1);
        await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: "Discard" })));
        expect(bar()).toBeNull();
        expect(seat("Shipping risk")).toBeDefined();
        expect(posted(calls)).toEqual([]);
      });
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
      correctness_agent: () => within(seat("Correctness")).getByLabelText("Agent"),
      correctness_model: () => model("Correctness"),
      correctness_effort: () => effort("Correctness"),
      shipping_risk_agent: () => within(seat("Shipping risk")).getByLabelText("Agent"),
      shipping_risk_model: () => model("Shipping risk"),
      shipping_risk_effort: () => effort("Shipping risk"),
      intent_agent: () => within(seat("Intent")).getByLabelText("Agent"),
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

describe("a council seat on Codex", () => {
  const NOTE = "One vendor: these seats can share blind spots.";
  const HALF = "Choose a Codex model and an effort for this seat.";
  const codex = { model: "gpt-5.6-sol", effort: "high" };
  const holding = (...models: AgentHeldModel[]): MachineHeld => ({ logins: [], skill: true, default: null, gateway: { key: true, management: false }, vims: null, agents: [{ provider: "claude", models: [{ model: "opus" }] }, { provider: "codex", models }] });
  const reported = { [ME]: holding({ model: "gpt-5.6-sol", efforts: ["high", "low"] }), [OTHER]: holding({ model: "gpt-5.6-sol", efforts: ["medium"] }, { model: "gpt-5.5-codex", efforts: ["low"] }) };
  const machines = [ME, OTHER, "gone"].map((id) => ({ id, name: id, listed: id !== "gone" })) as MachineView[];

  const field = (lens: Lens, label: string) => within(seat(lens)).getByLabelText(label) as HTMLSelectElement;
  const maybe = (lens: Lens, label: string) => within(seat(lens)).queryByLabelText(label);
  const pick = (lens: Lens, label: string, value: string) => fireEvent.change(field(lens, label), { target: { value } });
  const offered = (lens: Lens, label: string) => [...field(lens, label).options].map((o) => o.value).filter((v) => v !== "");

  async function showSeats(council: CouncilSettings | undefined, answers: Response[] = [], held: Record<string, MachineHeld> = {}) {
    const daemon = fakeDaemon({ "GET /api/factory": loaded }, ...answers);
    const state = { ...emptyState, synced: true, held, settings: settings(council && { council }) };
    await renderApp(<SettingsCouncil {...pageProps({ state, machines })} />);
    await screen.findByRole("region", { name: "Intent" });
    return daemon.calls;
  }

  describe("while seats are open", () => {
    it("starts every seat on Claude, with its Claude rows and no Codex ones", async () => {
      await showSeats(undefined);
      for (const lens of LENSES) {
        expect(chosen(field(lens, "Agent"))).toBe("Claude");
        expect([...field(lens, "Agent").options].map((o) => o.textContent)).toEqual(["Claude", "Codex", "Grok"]);
        expect(maybe(lens, "Model")).not.toBeNull();
        expect(maybe(lens, "Codex model")).toBeNull();
        expect(maybe(lens, "Codex effort")).toBeNull();
      }
      expect(bar()).toBeNull();
    });

    it("posts the Codex model and effort chosen beside the Claude ones, says them in the bar, and shows the seat on Codex after", async () => {
      const answer: CouncilSettings = { correctness: { model: "opus", effort: "max", codex: { model: "gpt-5.5-codex", effort: "low" } }, shipping_risk: {}, intent: {} };
      const calls = await showSeats({ correctness: { model: "opus", effort: "max" } }, [json(200, { settings: answer })], reported);
      pick("Correctness", "Agent", "codex");
      expect(maybe("Correctness", "Model")).toBeNull();
      expect(maybe("Correctness", "Effort")).toBeNull();
      pick("Correctness", "Codex model", "gpt-5.5-codex");
      pick("Correctness", "Codex effort", "low");
      expect(change("Correctness agent")).toContain("Correctness agent Claude → Codex");
      expect(change("Correctness Codex model")).toContain("Correctness Codex model empty → gpt-5.5-codex");
      expect(change("Correctness Codex effort")).toContain("Correctness Codex effort empty → low");
      await save();
      expect(posted(calls)[0]).toMatchObject({ url: "/api/council/settings" });
      expect(posted(calls)[0]!.body).toEqual(answer);
      await waitFor(() => expect(bar()).toBeNull());
      expect(field("Correctness", "Agent").value).toBe("codex");
      expect(field("Correctness", "Codex model").value).toBe("gpt-5.5-codex");
      expect(field("Correctness", "Codex effort").value).toBe("low");
    });

    it("posts null when a person puts a seat back on Claude, and shows the Claude model and effort it kept", async () => {
      const calls = await showSeats({ intent: { model: "opus", effort: "max", codex } }, [json(200, { settings: { intent: { model: "opus", effort: "max" } } })], reported);
      expect(field("Intent", "Codex model").value).toBe("gpt-5.6-sol");
      expect(field("Intent", "Codex effort").value).toBe("high");
      pick("Intent", "Agent", "claude");
      expect(model("Intent").textContent).toBe("opus");
      expect(effort("Intent").value).toBe("max");
      expect(within(bar()!).getAllByRole("listitem").map((li) => li.getAttribute("aria-label"))).toEqual(["Intent agent"]);
      await save();
      expect(posted(calls)[0]!.body).toEqual({ correctness: {}, shipping_risk: {}, intent: { model: "opus", effort: "max", codex: null } });
      await waitFor(() => expect(bar()).toBeNull());
      expect(field("Intent", "Agent").value).toBe("claude");
    });

    it("posts no codex for a seat nobody moved off Claude, and keeps one already on Codex", async () => {
      const calls = await showSeats({ correctness: { codex } }, [json(200, { settings: { correctness: { codex }, intent: { effort: "low" } } })]);
      fireEvent.change(effort("Intent"), { target: { value: "low" } });
      await save();
      const body = posted(calls)[0]!.body as Record<string, object>;
      expect(body).toEqual({ correctness: { codex }, shipping_risk: {}, intent: { effort: "low" } });
      expect("codex" in body.intent!).toBe(false);
    });

    it("keeps an unsaved Claude choice in the bar and in the save when the seat goes to Codex", async () => {
      const calls = await showSeats(undefined, [json(200, { settings: { intent: { effort: "low", codex } } })], reported);
      fireEvent.change(effort("Intent"), { target: { value: "low" } });
      pick("Intent", "Agent", "codex");
      pick("Intent", "Codex model", codex.model);
      pick("Intent", "Codex effort", codex.effort);
      expect(change("Intent effort")).toContain("Intent effort Factory's → low");
      await save();
      expect(posted(calls)[0]!.body).toMatchObject({ intent: { effort: "low", codex } });
    });

    it("has nothing to save when a seat goes to Codex and back before a save", async () => {
      await showSeats(undefined);
      pick("Intent", "Agent", "codex");
      pick("Intent", "Codex model", "gpt-5.6-sol");
      pick("Intent", "Agent", "claude");
      expect(bar()).toBeNull();
    });

    it.each([
      ["neither", {}, "Codex model"],
      ["a model alone", { "Codex model": "gpt-5.6-sol" }, "Codex effort"],
      ["a model of spaces", { "Codex model": "  ", "Codex effort": "low" }, "Codex model"],
      ["an effort alone", { "Codex effort": "low" }, "Codex model"],
    ])("sends nothing with %s chosen, and says so on the field that is missing", async (_, given, missing) => {
      const calls = await showSeats(undefined);
      pick("Shipping risk", "Agent", "codex");
      for (const [label, value] of Object.entries(given)) pick("Shipping risk", label, value);
      await save();
      expect(posted(calls)).toEqual([]);
      expect(row(field("Shipping risk", missing)).textContent).toContain(HALF);
      expect(bar()).not.toBeNull();
      expect(seat("Intent").textContent).not.toContain(HALF);
    });

    it("says the half-choice sentence once beside Save for two seats, and on each seat's own row", async () => {
      const errors = vi.spyOn(console, "error").mockImplementation(() => {});
      const calls = await showSeats(undefined);
      pick("Shipping risk", "Agent", "codex");
      pick("Intent", "Agent", "codex");
      pick("Intent", "Codex model", "gpt-5.6-sol");
      await save();
      expect(posted(calls)).toEqual([]);
      expect(within(bar()!).getAllByText(HALF)).toHaveLength(1);
      expect(row(field("Shipping risk", "Codex model")).textContent).toContain(HALF);
      expect(row(field("Intent", "Codex effort")).textContent).toContain(HALF);
      expect(errors).not.toHaveBeenCalled();
      errors.mockRestore();
    });

    it("drops the half-choice sentence once the seat goes back to Claude or gets its value", async () => {
      await showSeats(undefined);
      pick("Intent", "Agent", "codex");
      await save();
      expect(seat("Intent").textContent).toContain(HALF);
      pick("Intent", "Codex model", "gpt-5.6-sol");
      expect(seat("Intent").textContent).not.toContain(HALF);
    });

    it("puts the daemon's refusal of a seat's codex on that seat", async () => {
      await showSeats(undefined, [json(400, { error: "This fleet cannot run Codex yet.", field: "intent_codex" })]);
      pick("Intent", "Agent", "codex");
      pick("Intent", "Codex model", "gpt-5.6-sol");
      pick("Intent", "Codex effort", "low");
      await save();
      expect(row(field("Intent", "Codex model")).textContent).toContain("This fleet cannot run Codex yet.");
    });

    it("offers every model a machine of the fleet reports for Codex, with every effort reported for it", async () => {
      await showSeats(undefined, [], { ...reported, gone: holding({ model: "gpt-old", efforts: ["max"] }) });
      pick("Correctness", "Agent", "codex");
      expect(offered("Correctness", "Codex model")).toEqual(["gpt-5.6-sol", "gpt-5.5-codex"]);
      pick("Correctness", "Codex model", "gpt-5.6-sol");
      expect(offered("Correctness", "Codex effort")).toEqual(["low", "medium", "high"]);
      pick("Correctness", "Codex effort", "high");
      pick("Correctness", "Codex model", "gpt-5.5-codex");
      expect(offered("Correctness", "Codex effort")).toEqual(["low"]);
      expect(field("Correctness", "Codex effort").value).toBe("");
    });

    it("offers every effort for a model reported with none", async () => {
      await showSeats(undefined, [], { [ME]: holding({ model: "gpt-5.6-sol" }) });
      pick("Correctness", "Agent", "codex");
      pick("Correctness", "Codex model", "gpt-5.6-sol");
      expect(offered("Correctness", "Codex effort")).toEqual([...EFFORTS]);
    });

    it("takes a typed model and every effort when no machine reports a Codex model", async () => {
      await showSeats(undefined, [], { [ME]: holding() });
      pick("Correctness", "Agent", "codex");
      expect(field("Correctness", "Codex model").tagName).toBe("INPUT");
      expect(offered("Correctness", "Codex effort")).toEqual([...EFFORTS]);
    });

    it("still shows a held model and effort no machine reports", async () => {
      await showSeats({ correctness: { codex: { model: "gpt-older", effort: "max" } } }, [], reported);
      expect(field("Correctness", "Codex model").value).toBe("gpt-older");
      expect(field("Correctness", "Codex effort").value).toBe("max");
    });

    it("shows the one-vendor note with three seats on one agent, and not with mixed agents", async () => {
      await showSeats(undefined);
      expect(screen.getByText(NOTE)).toBeDefined();
      pick("Correctness", "Agent", "codex");
      expect(screen.queryByText(NOTE)).toBeNull();
      pick("Shipping risk", "Agent", "codex");
      expect(screen.queryByText(NOTE)).toBeNull();
      pick("Intent", "Agent", "codex");
      expect(screen.getByText(NOTE)).toBeDefined();
    });
  });
});

describe("a council seat on any open agent", () => {
  const NOTE = "One vendor: these seats can share blind spots.";
  const codex = { model: "gpt-5.6-sol", effort: "high" };
  const grok = { provider: "grok", model: "grok-4.5", effort: "high" } as const;
  const antigravity = { provider: "antigravity", model: "gemini-3.6-flash-high" } as const;

  const field = (lens: Lens, label: string) => within(seat(lens)).getByLabelText(label) as HTMLSelectElement | HTMLInputElement;
  const pick = (lens: Lens, label: string, value: string) => fireEvent.change(field(lens, label), { target: { value } });
  const agents = (lens: Lens) => [...(field(lens, "Agent") as HTMLSelectElement).options].map((o) => o.textContent);
  const labels = (lens: Lens) =>
    [...seat(lens).querySelectorAll("label")].map((l) => l.textContent);
  const edited = () => within(bar()!).getAllByRole("listitem").map((li) => li.getAttribute("aria-label"));
  const body = (calls: { method: string; body: unknown }[]) => posted(calls)[0]!.body;

  async function showSeats(council?: CouncilSettings, ...answers: Response[]) {
    const { calls } = await show(council, loading, ...answers);
    return calls;
  }

  it.each([
    ["Codex and Grok", false, ["Claude", "Codex", "Grok"]],
    ["all three", true, ["Claude", "Codex", "Grok", "Antigravity"]],
  ])("offers Claude and only what is open with %s open, and starts every seat on Claude", async (_, antigravityOpen, names) => {
    seatsOn.antigravity = antigravityOpen;
    await showSeats();
    for (const lens of LENSES) {
      expect(agents(lens)).toEqual(names);
      expect(field(lens, "Agent").value).toBe("claude");
      expect(labels(lens)).toEqual(["Lens", "Agent", "Model", "Effort"]);
    }
  });

  describe("while all are open", () => {
    beforeEach(() => {
      seatsOn.antigravity = true;
    });

    it("asks a Grok seat for a model and an effort, and posts both in agent beside the Claude ones", async () => {
      const answer: CouncilSettings = { correctness: { model: "opus", agent: grok }, shipping_risk: {}, intent: {} };
      const calls = await showSeats({ correctness: { model: "opus" } }, json(200, { settings: answer }));
      pick("Correctness", "Agent", "grok");
      expect(labels("Correctness")).toEqual(["Lens", "Agent", "Grok model", "Grok effort"]);
      expect([...(field("Correctness", "Grok effort") as HTMLSelectElement).options].map((o) => o.textContent)).toEqual(["Choose an effort", ...EFFORTS]);
      pick("Correctness", "Grok model", " grok-4.5 ");
      pick("Correctness", "Grok effort", "high");
      expect(edited()).toEqual(["Correctness agent", "Correctness Grok model", "Correctness Grok effort"]);
      expect(change("Correctness agent")).toContain("Claude → Grok");
      await save();
      expect(body(calls)).toEqual(answer);
      await waitFor(() => expect(bar()).toBeNull());
      expect(field("Correctness", "Agent").value).toBe("grok");
      expect(field("Correctness", "Grok model").value).toBe("grok-4.5");
      expect(field("Correctness", "Grok effort").value).toBe("high");
    });

    it("asks an Antigravity seat for a model alone, and posts no effort", async () => {
      const answer: CouncilSettings = { correctness: {}, shipping_risk: { agent: antigravity }, intent: {} };
      const calls = await showSeats(undefined, json(200, { settings: answer }));
      pick("Shipping risk", "Agent", "antigravity");
      expect(labels("Shipping risk")).toEqual(["Lens", "Agent", "Antigravity model"]);
      pick("Shipping risk", "Antigravity model", antigravity.model);
      expect(edited()).toEqual(["Shipping risk agent", "Shipping risk Antigravity model"]);
      expect(change("Shipping risk agent")).toContain("Claude → Antigravity");
      await save();
      expect(body(calls)).toEqual(answer);
      await waitFor(() => expect(bar()).toBeNull());
      expect(field("Shipping risk", "Antigravity model").value).toBe(antigravity.model);
    });

    describe("with models reported for Antigravity", () => {
      const holding = (...models: AgentHeldModel[]): MachineHeld => ({ logins: [], skill: true, default: null, gateway: { key: true, management: false }, vims: null, agents: [{ provider: "codex", models: [{ model: "gpt-5.6-sol" }] }, { provider: "antigravity", models }] });
      const machines = [ME, OTHER, "gone"].map((id) => ({ id, name: id, listed: id !== "gone" })) as MachineView[];
      const reported = { [ME]: holding({ model: "gemini-4-neon-low" }), [OTHER]: holding({ model: "gemini-4-neon-low" }, { model: "gemini-4-neon-high" }), gone: holding({ model: "gemini-lost" }) };
      const options = () => [...(field("Intent", "Antigravity model") as HTMLSelectElement).options].map((o) => o.textContent);

      async function showHeld(held: Record<string, MachineHeld>, council?: CouncilSettings, ...answers: Response[]) {
        const daemon = fakeDaemon({ "GET /api/factory": loaded }, ...answers);
        const state = { ...emptyState, synced: true, held, settings: settings(council && { council }) };
        await renderApp(<SettingsCouncil {...pageProps({ state, machines })} />);
        await screen.findByRole("region", { name: "Intent" });
        return daemon.calls;
      }

      it("offers every model a machine of the fleet reports for Antigravity, and posts the one picked", async () => {
        const answer: CouncilSettings = { correctness: {}, shipping_risk: {}, intent: { agent: { provider: "antigravity", model: "gemini-4-neon-high" } } };
        const calls = await showHeld(reported, undefined, json(200, { settings: answer }));
        pick("Intent", "Agent", "antigravity");
        expect(options()).toEqual(["Choose a model", "gemini-4-neon-low", "gemini-4-neon-high"]);
        expect(field("Intent", "Antigravity model").value).toBe("");
        pick("Intent", "Antigravity model", "gemini-4-neon-high");
        await save();
        expect(body(calls)).toEqual(answer);
      });

      it("still shows a stored model no machine reports", async () => {
        await showHeld(reported, { intent: { agent: antigravity } });
        expect(field("Intent", "Antigravity model").value).toBe(antigravity.model);
        expect(options()).toEqual(["Choose a model", "gemini-4-neon-low", "gemini-4-neon-high", antigravity.model]);
      });

      it("takes a typed model when no machine reports one, for Antigravity and for Grok", async () => {
        await showHeld({ [ME]: holding() });
        pick("Intent", "Agent", "antigravity");
        expect(field("Intent", "Antigravity model").tagName).toBe("INPUT");
        pick("Intent", "Agent", "grok");
        expect(field("Intent", "Grok model").tagName).toBe("INPUT");
      });

      describe("and for Grok", () => {
        const reporting = (...models: string[]): MachineHeld => ({ ...holding(), agents: [{ provider: "grok", models: models.map((model) => ({ model })) }] });
        const both = { [ME]: reporting("grok-4.7"), [OTHER]: reporting("grok-4.7", "grok-4.6") };
        const listed = () => [...(field("Intent", "Grok model") as HTMLSelectElement).options].map((o) => o.textContent);
        const efforts = () => [...(field("Intent", "Grok effort") as HTMLSelectElement).options].map((o) => o.value).filter(Boolean);

        it("offers every model a machine of the fleet reports for Grok, with every effort, and posts the one picked", async () => {
          const answer: CouncilSettings = { correctness: {}, shipping_risk: {}, intent: { agent: { provider: "grok", model: "grok-4.6", effort: "max" } } };
          const calls = await showHeld(both, undefined, json(200, { settings: answer }));
          pick("Intent", "Agent", "grok");
          expect(listed()).toEqual(["Choose a model", "grok-4.7", "grok-4.6"]);
          expect(efforts()).toEqual([...EFFORTS]);
          pick("Intent", "Grok model", "grok-4.6");
          pick("Intent", "Grok effort", "max");
          await save();
          expect(body(calls)).toEqual(answer);
        });

        it("keeps a stored model no machine reports, also on save", async () => {
          const answer: CouncilSettings = { correctness: {}, shipping_risk: {}, intent: { agent: { ...grok, effort: "low" } } };
          const calls = await showHeld(both, { intent: { agent: grok } }, json(200, { settings: answer }));
          expect(field("Intent", "Grok model").value).toBe(grok.model);
          expect(listed()).toEqual(["Choose a model", "grok-4.7", "grok-4.6", grok.model]);
          pick("Intent", "Grok effort", "low");
          await save();
          expect(body(calls)).toEqual(answer);
        });
      });
    });

    it("keeps every seat's own agent when another seat is saved", async () => {
      const held: CouncilSettings = { correctness: { agent: grok }, shipping_risk: { agent: antigravity }, intent: { codex } };
      const calls = await showSeats(held, json(200, { settings: held }));
      pick("Correctness", "Grok effort", "low");
      await save();
      expect(body(calls)).toEqual({ ...held, correctness: { agent: { ...grok, effort: "low" } } });
    });

    it.each([
      ["keeps", "another seat is saved", "Correctness", "Grok effort", "low", { correctness: { agent: { ...grok, effort: "low" } } }],
      ["drops", "its model is changed", "Shipping risk", "Antigravity model", "gemini-3.6-pro", { shipping_risk: { agent: { ...antigravity, model: "gemini-3.6-pro" } } }],
    ] as const)("%s the effort an Antigravity seat was stored with when %s", async (_verb, _when, lens, label, value, sent) => {
      const held: CouncilSettings = { correctness: { agent: grok }, shipping_risk: { agent: { ...antigravity, effort: "medium" } }, intent: {} };
      const calls = await showSeats(held, json(200, { settings: { ...held, ...sent } }));
      expect(labels("Shipping risk")).toEqual(["Lens", "Agent", "Antigravity model"]);
      pick(lens, label, value);
      await save();
      expect(body(calls)).toEqual({ ...held, ...sent });
    });

    it("gives a seat that moves to Antigravity no effort from the agent it left", async () => {
      const calls = await showSeats({ intent: { effort: "max", agent: grok } }, json(200, { settings: {} }));
      pick("Intent", "Agent", "antigravity");
      pick("Intent", "Antigravity model", antigravity.model);
      await save();
      expect(body(calls)).toEqual({ correctness: {}, shipping_risk: {}, intent: { effort: "max", agent: antigravity } });
    });

    it("posts a null agent when a person puts a seat back on Claude, and shows the Claude model it kept", async () => {
      const calls = await showSeats({ intent: { model: "opus", agent: grok } }, json(200, { settings: { intent: { model: "opus" } } }));
      pick("Intent", "Agent", "claude");
      expect(model("Intent").textContent).toBe("opus");
      expect(edited()).toEqual(["Intent agent"]);
      await save();
      expect(body(calls)).toEqual({ correctness: {}, shipping_risk: {}, intent: { model: "opus", agent: null } });
      await waitFor(() => expect(bar()).toBeNull());
      expect(field("Intent", "Agent").value).toBe("claude");
    });

    it.each([
      ["Codex to Grok", { codex }, "grok", { "Grok model": "grok-4.5", "Grok effort": "high" }, { agent: grok }],
      ["Grok to Codex", { agent: grok }, "codex", { "Codex model": codex.model, "Codex effort": codex.effort }, { codex }],
      ["Grok to Antigravity", { agent: grok }, "antigravity", { "Antigravity model": antigravity.model }, { agent: antigravity }],
    ])("names one agent alone when a seat moves from %s", async (_, held, to, typed, sent) => {
      const calls = await showSeats({ intent: held }, json(200, { settings: { intent: sent } }));
      pick("Intent", "Agent", to);
      for (const [label, value] of Object.entries(typed)) pick("Intent", label, value);
      await save();
      expect(body(calls)).toEqual({ correctness: {}, shipping_risk: {}, intent: sent });
    });

    const GROK_HALF = "Choose a Grok model and an effort for this seat.";
    const ANTIGRAVITY_HALF = "Choose an Antigravity model for this seat.";
    it.each([
      ["a Grok seat with neither", "grok", {}, "Grok model", GROK_HALF],
      ["a Grok seat with a model of spaces", "grok", { "Grok model": "  ", "Grok effort": "low" }, "Grok model", GROK_HALF],
      ["a Grok seat with a model alone", "grok", { "Grok model": "grok-4.5" }, "Grok effort", GROK_HALF],
      ["an Antigravity seat with no model", "antigravity", {}, "Antigravity model", ANTIGRAVITY_HALF],
    ])("sends nothing for %s, and says so on the field that is missing until it is filled", async (_, agent, given, missing, said) => {
      const calls = await showSeats();
      pick("Intent", "Agent", agent);
      for (const [label, value] of Object.entries(given)) pick("Intent", label, value);
      await save();
      expect(posted(calls)).toEqual([]);
      expect(row(field("Intent", missing)).textContent).toContain(said);
      expect(within(bar()!).getByText(said)).toBeDefined();
      pick("Intent", missing, "max");
      expect(seat("Intent").textContent).not.toContain(said);
    });

    it("says each agent's own half-choice sentence once beside Save", async () => {
      await showSeats();
      pick("Correctness", "Agent", "grok");
      pick("Shipping risk", "Agent", "grok");
      pick("Intent", "Agent", "antigravity");
      await save();
      expect(within(bar()!).getAllByText(GROK_HALF)).toHaveLength(1);
      expect(within(bar()!).getAllByText(ANTIGRAVITY_HALF)).toHaveLength(1);
    });

    it.each([
      ["intent_agent", "grok", "Agent"],
      ["intent_agent_model", "grok", "Grok model"],
      ["intent_agent_effort", "grok", "Grok effort"],
      ["intent_agent_model", "antigravity", "Antigravity model"],
    ])("puts the daemon's refusal of %s on a %s seat's own row", async (named, agent, label) => {
      const held = agent === "grok" ? grok : antigravity;
      await showSeats({ intent: { agent: held } }, json(422, { error: "The daemon said no.", field: named }));
      pick("Intent", `${agent === "grok" ? "Grok" : "Antigravity"} model`, "another");
      await save();
      expect(row(field("Intent", label)).textContent).toContain("The daemon said no.");
    });

    it("shows the one-vendor note with three seats on one agent, and not with mixed agents", async () => {
      await showSeats({ correctness: { agent: grok }, shipping_risk: { agent: grok }, intent: { agent: antigravity } });
      expect(screen.queryByText(NOTE)).toBeNull();
      pick("Intent", "Agent", "grok");
      expect(screen.getByText(NOTE)).toBeDefined();
    });
  });
});

describe("a council of any number of seats", () => {
  const FIVE: CouncilSettings = {
    seats: [
      { lens: "correctness", model: "opus" },
      { lens: "correctness", model: "fable", effort: "max" },
      { lens: "shipping_risk" },
      { lens: "intent", model: "sonnet" },
      { lens: "intent", effort: "low" },
    ],
  };
  const names = () => screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent);
  const at = (name: string) => within(screen.getByRole("region", { name }));
  const select = (name: string, label: string) => at(name).getByLabelText(label) as HTMLSelectElement;
  const remove = (name: string) => fireEvent.click(at(name).getByRole("button", { name: `Remove seat ${name}` }));
  const add = () => fireEvent.click(screen.getByRole("button", { name: "Add seat" }));
  const edited = () => within(bar()!).getAllByRole("listitem").map((li) => li.textContent?.replace(/^ · /, ""));
  const body = (calls: { method: string; body: unknown }[]) => posted(calls)[0]!.body;
  const NOTE = "One vendor: these seats can share blind spots.";
  const nobody = (lens: string) => screen.queryByText(`No seat checks ${lens}. The factory will not merge on its own.`);

  it("lists every seat in order, numbers the ones that share a lens, and gives each its own rows", async () => {
    await show(FIVE, loading);
    expect(names()).toEqual(["Correctness 1", "Correctness 2", "Shipping risk", "Intent 1", "Intent 2"]);
    for (const name of names()) expect([...screen.getByRole("region", { name: name! }).querySelectorAll("label")].map((l) => l.textContent)).toEqual(["Lens", "Agent", "Model", "Effort"]);
    expect(at("Correctness 2").getByLabelText("Model").textContent).toBe("fable");
    expect(select("Correctness 2", "Effort").value).toBe("max");
    expect(select("Intent 2", "Effort").value).toBe("low");
    expect([...select("Shipping risk", "Lens").options].map((o) => [o.value, o.textContent])).toEqual([
      ["correctness", "Correctness"],
      ["shipping_risk", "Shipping risk"],
      ["intent", "Intent"],
    ]);
    expect(bar()).toBeNull();
  });

  it("names each Remove seat button by its seat, and shows the same two words on every one", async () => {
    await show(FIVE, loading);
    const buttons = screen.getAllByRole("button", { name: /^Remove seat/ });
    expect(buttons.map((b) => b.getAttribute("aria-label"))).toEqual(["Remove seat Correctness 1", "Remove seat Correctness 2", "Remove seat Shipping risk", "Remove seat Intent 1", "Remove seat Intent 2"]);
    expect(buttons.map((b) => b.textContent)).toEqual(Array(5).fill("Remove seat"));
  });

  it("shows a seat whose lens this build does not know, and lets a person choose another", async () => {
    const { calls } = await show({ seats: [{ lens: "unknown", model: "opus" }, { lens: "intent" }] }, loading, json(200, { settings: { seats: [{ lens: "correctness", model: "opus" }, { lens: "intent" }] } }));
    expect(names()).toEqual(["Unknown lens", "Intent"]);
    expect(screen.getByRole("region", { name: "Unknown lens" }).textContent).toContain("This build does not know this lens. Choose another before you save.");
    expect(select("Unknown lens", "Lens").value).toBe("unknown");
    expect([...select("Unknown lens", "Lens").options].map((o) => o.textContent)).toEqual(["Unknown lens", "Correctness", "Shipping risk", "Intent"]);
    expect([...select("Intent", "Lens").options].map((o) => o.textContent)).toEqual(["Correctness", "Shipping risk", "Intent"]);
    fireEvent.change(select("Unknown lens", "Lens"), { target: { value: "correctness" } });
    expect(names()).toEqual(["Correctness", "Intent"]);
    expect(edited()).toEqual(["Correctness lens Unknown lens → Correctness"]);
    await save();
    expect(body(calls)).toEqual({ seats: [{ lens: "correctness", model: "opus" }, { lens: "intent" }] });
  });

  it("adds a seat on correctness with Factory's model and effort at the end, and posts the list", async () => {
    const answer: CouncilSettings = { seats: [{ lens: "correctness", model: "opus" }, { lens: "shipping_risk" }, { lens: "intent" }, { lens: "correctness", effort: "high" }] };
    const { calls } = await show({ correctness: { model: "opus" } }, loading, json(200, { settings: answer }));
    add();
    expect(names()).toEqual(["Correctness 1", "Shipping risk", "Intent", "Correctness 2"]);
    expect(at("Correctness 2").getByLabelText("Model").textContent).toBe("Factory's");
    expect(edited()).toEqual(["Correctness 2 seat not listed → added"]);
    fireEvent.change(select("Correctness 2", "Effort"), { target: { value: "high" } });
    expect(edited()).toEqual(["Correctness 2 seat not listed → added", "Correctness 2 effort Factory's → high"]);
    await save();
    expect(body(calls)).toEqual({ seats: [{ lens: "correctness", model: "opus" }, { lens: "shipping_risk" }, { lens: "intent" }, { lens: "correctness", effort: "high" }] });
    await waitFor(() => expect(bar()).toBeNull());
    expect(names()).toEqual(["Correctness 1", "Shipping risk", "Intent", "Correctness 2"]);
    expect(select("Correctness 2", "Effort").value).toBe("high");
  });

  it("removes a seat from the middle, posts the rest in order, and shows them after with nothing left to save", async () => {
    const rest: CouncilSettings = { seats: FIVE.seats!.filter((_, i) => i !== 1) };
    const { calls } = await show(FIVE, loading, json(200, { settings: rest }));
    fireEvent.change(select("Intent 2", "Effort"), { target: { value: "max" } });
    fireEvent.change(select("Correctness 2", "Effort"), { target: { value: "low" } });
    remove("Correctness 2");
    expect(names()).toEqual(["Correctness", "Shipping risk", "Intent 1", "Intent 2"]);
    expect(edited()).toEqual(["Correctness 2 seat listed → removed", "Intent 2 effort low → max"]);
    await save();
    expect(body(calls)).toEqual({ seats: [{ lens: "correctness", model: "opus" }, { lens: "shipping_risk" }, { lens: "intent", model: "sonnet" }, { lens: "intent", effort: "max" }] });
    await waitFor(() => expect(bar()).toBeNull());
    expect(names()).toEqual(["Correctness", "Shipping risk", "Intent 1", "Intent 2"]);
    expect(at("Intent 1").getByLabelText("Model").textContent).toBe("sonnet");
  });

  it("brings a removed seat back, and drops an added one, with Discard", async () => {
    await show(FIVE, loading);
    remove("Shipping risk");
    add();
    expect(names()).toEqual(["Correctness 1", "Correctness 2", "Intent 1", "Intent 2", "Correctness 3"]);
    fireEvent.click(within(bar()!).getByRole("button", { name: "Discard" }));
    expect(names()).toEqual(["Correctness 1", "Correctness 2", "Shipping risk", "Intent 1", "Intent 2"]);
    expect(bar()).toBeNull();
  });

  it("has nothing to save when a seat is added and removed before a save", async () => {
    await show(undefined, loading);
    add();
    fireEvent.change(select("Correctness 2", "Agent"), { target: { value: "codex" } });
    fireEvent.change(select("Correctness 2", "Agent"), { target: { value: "claude" } });
    expect(edited()).toEqual(["Correctness 2 seat not listed → added"]);
    fireEvent.change(select("Correctness 2", "Effort"), { target: { value: "low" } });
    remove("Correctness 2");
    expect(names()).toEqual([...LENSES]);
    expect(bar()).toBeNull();
  });

  it("removes down to one seat and no further", async () => {
    const { calls } = await show(undefined, loading, json(200, { settings: { seats: [{ lens: "intent" }] } }));
    remove("Correctness");
    const gone = () => at("Intent").getByRole("button", { name: "Remove seat Intent" }) as HTMLButtonElement;
    expect(gone().disabled).toBe(false);
    remove("Shipping risk");
    expect(names()).toEqual(["Intent"]);
    expect(gone().disabled).toBe(true);
    await save();
    expect(body(calls)).toEqual({ seats: [{ lens: "intent" }] });
  });

  it("changes a seat's lens through the bar, and says which lens no seat checks", async () => {
    const { calls } = await show(undefined, loading, json(200, { settings: { seats: [{ lens: "correctness" }, { lens: "intent" }, { lens: "intent" }] } }));
    for (const lens of ["correctness", "shipping risk", "intent"]) expect(nobody(lens)).toBeNull();
    fireEvent.change(select("Shipping risk", "Lens"), { target: { value: "intent" } });
    expect(names()).toEqual(["Correctness", "Intent 1", "Intent 2"]);
    expect(edited()).toEqual(["Intent 1 lens Shipping risk → Intent"]);
    expect(nobody("shipping risk")).not.toBeNull();
    expect(nobody("correctness")).toBeNull();
    await save();
    expect(body(calls)).toEqual({ seats: [{ lens: "correctness" }, { lens: "intent" }, { lens: "intent" }] });
  });

  it("warns of one vendor from two seats up, and not for one seat alone or for mixed agents", async () => {
    await show({ seats: [{ lens: "correctness" }, { lens: "correctness" }] }, loading);
    expect(screen.queryByText(NOTE)).not.toBeNull();
    fireEvent.change(select("Correctness 2", "Agent"), { target: { value: "codex" } });
    expect(screen.queryByText(NOTE)).toBeNull();
    remove("Correctness 2");
    expect(screen.queryByText(NOTE)).toBeNull();
  });

  it("puts the daemon's refusal of the third seat sent on that seat, though an earlier one was removed", async () => {
    const message = "effort is one of low, medium, high, xhigh or max";
    await show(FIVE, loading, json(422, { error: message, field: "seats_2_effort" }));
    remove("Correctness 1");
    fireEvent.change(select("Intent 1", "Effort"), { target: { value: "low" } });
    await save();
    await waitFor(() => expect(row(select("Intent 1", "Effort")).textContent).toContain(message));
    expect(row(select("Intent 2", "Effort")).textContent).not.toContain(message);
    expect(names()).toEqual(["Correctness", "Shipping risk", "Intent 1", "Intent 2"]);
  });

  it("asks for each half-chosen seat's own value, and posts nothing", async () => {
    const { calls } = await show(FIVE, loading);
    fireEvent.change(select("Correctness 2", "Agent"), { target: { value: "codex" } });
    await save();
    expect(posted(calls)).toEqual([]);
    expect(row(select("Correctness 2", "Codex model")).textContent).toContain("Choose a Codex model and an effort for this seat.");
    expect(within(screen.getByRole("region", { name: "Correctness 1" })).queryByLabelText("Codex model")).toBeNull();
  });

  it("sends an agent the page does not offer back as it was stored", async () => {
    const codex = { model: "gpt-5.6-sol", effort: "high" };
    const agent = { provider: "grok", model: "grok-4.5", effort: "high" } as const;
    const antigravity = { provider: "antigravity", model: "gemini-3.6-flash-high" } as const;
    const { calls } = await show({ seats: [{ lens: "correctness", codex }, { lens: "correctness", agent }, { lens: "shipping_risk", agent: antigravity }, { lens: "intent" }] }, loading, json(200, { settings: {} }));
    fireEvent.change(select("Intent", "Effort"), { target: { value: "low" } });
    await save();
    expect(body(calls)).toEqual({ seats: [{ lens: "correctness", codex }, { lens: "correctness", agent }, { lens: "shipping_risk", agent: antigravity }, { lens: "intent", effort: "low" }] });
  });

  it("locks Add seat, Remove seat and Lens with the rest when the acting coordinator is too old", async () => {
    fakeDaemon({ "GET /api/factory": loading });
    const state = { ...emptyState, synced: true, settings: settings({ council: FIVE }), protocols: { "machine-2": COUNCIL_SETTINGS_SINCE - 1 }, protocol: COUNCIL_SETTINGS_SINCE };
    await renderApp(<SettingsCouncil {...pageProps({ state, machines: [view("machine-1"), view("machine-2", true)], here: "machine-1" })} />);
    await screen.findByRole("heading", { name: "Council" });
    for (const button of [...screen.getAllByRole("button", { name: /^Remove seat / }), screen.getByRole("button", { name: "Add seat" })]) expect((button as HTMLButtonElement).disabled).toBe(true);
    expect((select("Intent 2", "Lens").closest("fieldset") as HTMLFieldSetElement).disabled).toBe(true);
  });

  describe("when the list changes elsewhere under an edit", () => {
    const TWO: CouncilSettings = { seats: [{ lens: "shipping_risk" }, { lens: "intent" }] };

    async function moving(answer: Response) {
      const daemon = fakeDaemon({ "GET /api/factory": loading }, answer);
      let arrive: () => void = () => {};
      function Page() {
        const [council, setCouncil] = useState(FIVE);
        useEffect(() => {
          arrive = () => setCouncil(TWO);
        }, []);
        const [seq] = useState(1);
        return <SettingsCouncil {...pageProps({ state: { ...emptyState, synced: true, settings: { ...settings({ council }), seq } } })} />;
      }
      await renderApp(<Page />);
      await screen.findByRole("heading", { name: "Council" });
      return { calls: daemon.calls, arrive: () => act(async () => arrive()) };
    }

    it("keeps the edit on its own seat, says the list changed, and asks for a look before it replaces it", async () => {
      const kept = FIVE.seats!.map((s, i) => (i === 1 ? { ...s, effort: "low" } : s));
      const { calls, arrive } = await moving(json(200, { settings: { seats: kept } }));
      fireEvent.change(select("Correctness 2", "Effort"), { target: { value: "low" } });
      await arrive();
      expect(names()).toEqual(["Correctness 1", "Correctness 2", "Shipping risk", "Intent 1", "Intent 2"]);
      expect(screen.getByText("The list of seats changed elsewhere since you edited it. Save replaces it with this one; Discard shows it.")).toBeDefined();
      fireEvent.click(within(bar()!).getByRole("button", { name: "Look again" }));
      expect(posted(calls)).toEqual([]);
      await save();
      expect(body(calls)).toEqual({ seats: kept });
    });

    it("shows the new list at once with no edit, and after Discard with one", async () => {
      const { arrive } = await moving(json(500, {}));
      fireEvent.change(select("Correctness 2", "Effort"), { target: { value: "low" } });
      await arrive();
      fireEvent.click(within(bar()!).getByRole("button", { name: "Discard" }));
      expect(names()).toEqual(["Shipping risk", "Intent"]);
    });
  });
});
