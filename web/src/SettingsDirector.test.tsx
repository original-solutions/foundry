import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { emptyState, type MachineView } from "./fleet";
import { DIRECTOR_SETTINGS_SINCE, LEARNINGS_SINCE } from "./generated/limits";
import type { DirectorSettings, SharedSettings } from "./generated/wire";
import { SettingsDirector } from "./SettingsDirector";
import { settingsToFind } from "./settingSpots";
import { settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const defaults: DirectorSettings = { needs_info: "off", stuck_retry: "off", answers_per_issue: 1, paused: false, disputed_finding: "off", compact_at: 150000, days_kept: 7 };

const bar = () => screen.queryByRole("region", { name: "Unsaved changes" });
const running = () => screen.getByRole("switch", { name: "Run the Director" }) as HTMLInputElement;
const answers = () => screen.getByRole("spinbutton", { name: "Answers per issue" }) as HTMLInputElement;
const compactAt = () => screen.getByRole("spinbutton", { name: "Compact at" }) as HTMLInputElement;
const daysKept = () => screen.getByRole("spinbutton", { name: "Days kept" }) as HTMLInputElement;
const row = (el: HTMLElement) => el.closest("[data-row]") as HTMLElement;
const kind = (name: string) => screen.getByRole("radiogroup", { name });

async function show(director: DirectorSettings | undefined, ...answers: Response[]) {
  const calls = fakeDaemon({ "GET /api/director/learnings": () => json(200, { learnings: [] }), "GET /api/director/counts": noCounts }, ...answers).calls;
  const state = { ...emptyState, synced: true, settings: settings(director ? { director } : {}) };
  await renderApp(<SettingsDirector {...pageProps({ state })} />);
  await screen.findByRole("heading", { name: "Director" });
  return calls;
}

const noCounts = () => json(200, { needs_info: { decided: 0, unchanged: 0 }, stuck_retry: { decided: 0, unchanged: 0 } });
const posted = (calls: { url: string; method: string; body: unknown }[]) => calls.filter((c) => c.method === "POST");

describe("director", () => {
  describe("the page", () => {
    it("has the heading, the line under it, the two sections and their rows, and no save bar before an edit", async () => {
      await show(undefined);
      const page = screen.getByRole("region", { name: "Director" });
      expect(page.getAttribute("aria-describedby")).toBeTruthy();
      expect(screen.getByText("Drafts answers and retries for runs that stopped for you, and rules on disputed review findings. You send, edit or leave each draft.")).toBeDefined();

      const answer = screen.getByRole("region", { name: "What it may answer" });
      expect(within(answer).getByText("Each kind of stop earns its own trust. Draft shows you the answer first. Send retries without you.")).toBeDefined();
      expect(within(answer).getByText("Run needs info")).toBeDefined();
      expect(within(answer).getByText("The run asked questions before building.")).toBeDefined();
      expect(within(answer).getByText("Stuck on a fault that is not the run's")).toBeDefined();
      expect(within(answer).getByText("A server error from the model, or a required check that is red on main too. The factory writes the retry itself.")).toBeDefined();

      const limits = screen.getByRole("region", { name: "Limits" });
      expect(within(limits).getByText("What stops it from going round in circles")).toBeDefined();
      expect(within(limits).getByText("Answers per issue")).toBeDefined();
      expect(within(limits).getByText("A run that stops again after the Director answered goes to you.")).toBeDefined();

      expect(bar()).toBeNull();
    });

    it("offers Off and Draft for a run that needs info", async () => {
      await show(undefined);
      const needsInfo = within(kind("Run needs info")).getAllByRole("radio");
      expect(needsInfo.map((o) => o.textContent)).toEqual(["Off", "Draft"]);
      expect(needsInfo.map((o) => o.getAttribute("aria-checked"))).toEqual(["true", "false"]);
    });

    it("shows Disputed finding with Off and Rule directly after the stuck row, with its help", async () => {
      await show(undefined);
      const answer = screen.getByRole("region", { name: "What it may answer" });
      const groups = within(answer).getAllByRole("radiogroup").map((g) => g.getAttribute("aria-label"));
      expect(groups).toEqual(["Run needs info", "Stuck on a fault that is not the run's", "Disputed finding"]);
      expect(row(within(answer).getByText("Stuck on a fault that is not the run's")).nextElementSibling).toBe(row(kind("Disputed finding")));
      expect(within(answer).getByText("Disputed finding")).toBeDefined();
      const help = within(answer).getByText("When a build session disputes a review finding, the Director rules on it with no person: wrong, stands or unsure.");
      expect(row(kind("Disputed finding")).contains(help)).toBe(true);
      const disputed = within(kind("Disputed finding")).getAllByRole("radio");
      expect(disputed.map((o) => o.textContent)).toEqual(["Off", "Rule"]);
      expect(disputed.map((o) => o.getAttribute("aria-checked"))).toEqual(["true", "false"]);
    });

    it("says a disputed Council finding goes to the person", async () => {
      await show(defaults);
      const answer = screen.getByRole("region", { name: "What it may answer" });
      expect(within(answer).getByText("A disputed Council finding goes to you, because the Director does not rule on Council findings yet.")).toBeDefined();
    });

    it("reads a saved Rule", async () => {
      await show({ ...defaults, disputed_finding: "rule" });
      expect(within(kind("Disputed finding")).getByRole("radio", { name: "Rule" }).getAttribute("aria-checked")).toBe("true");
    });

    it("reads settings that never named the mode as Off", async () => {
      await show({ needs_info: "off", stuck_retry: "off", answers_per_issue: 1, paused: false });
      expect(within(kind("Disputed finding")).getByRole("radio", { name: "Off" }).getAttribute("aria-checked")).toBe("true");
    });

    it("saves Rule for a disputed finding through the save bar", async () => {
      const calls = await show(undefined, json(200, { settings: { ...defaults, disputed_finding: "rule" } }));
      fireEvent.click(within(kind("Disputed finding")).getByRole("radio", { name: "Rule" }));
      expect(bar()?.textContent).toContain("Disputed finding Off → Rule");
      expect(posted(calls)).toHaveLength(0);
      await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ needs_info: "off", stuck_retry: "off", answers_per_issue: 1, paused: false, disputed_finding: "rule", compact_at: 150000, days_kept: 7, loaded: defaults });
      await waitFor(() => expect(bar()).toBeNull());
      expect(within(kind("Disputed finding")).getByRole("radio", { name: "Rule" }).getAttribute("aria-checked")).toBe("true");
    });

    it("keeps a saved Rule when Pause is pressed", async () => {
      const calls = await show({ ...defaults, disputed_finding: "rule" }, json(200, { settings: { ...defaults, disputed_finding: "rule", paused: true } }));
      fireEvent.click(running());
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ needs_info: "off", stuck_retry: "off", answers_per_issue: 1, paused: true, disputed_finding: "rule", compact_at: 150000, days_kept: 7, loaded: { ...defaults, disputed_finding: "rule" } });
    });

    it("saves Draft for a run that needs info", async () => {
      const calls = await show(undefined, json(200, { settings: { ...defaults, needs_info: "draft" } }));
      fireEvent.click(within(kind("Run needs info")).getByRole("radio", { name: "Draft" }));
      await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ needs_info: "draft", stuck_retry: "off", answers_per_issue: 1, paused: false, disputed_finding: "off", compact_at: 150000, days_kept: 7, loaded: defaults });
    });

    it("reads a fleet that never saved as off, off, 1 and running", async () => {
      await show(undefined);
      expect(answers().value).toBe("1");
      expect(running().checked).toBe(true);
      expect(screen.getByText("While it is off, drafts stay, nothing is sent, and no ruling is asked.")).toBeDefined();
    });

    it("reads the fleet's saved values", async () => {
      await show({ ...defaults, answers_per_issue: 3, paused: true });
      expect(answers().value).toBe("3");
      expect(running().checked).toBe(false);
    });
  });

  describe("the stuck row's retry draft", () => {
    const stuckLabel = "Stuck on a fault that is not the run's";
    const stuckRow = () => row(screen.getByText(stuckLabel));

    it("offers Off, Draft and Send for a stuck run, with Off chosen, and no not offered yet text", async () => {
      await show(undefined);
      const stuck = within(kind(stuckLabel)).getAllByRole("radio");
      expect(stuck.map((o) => o.textContent)).toEqual(["Off", "Draft", "Send"]);
      expect(stuck.map((o) => o.getAttribute("aria-checked"))).toEqual(["true", "false", "false"]);
      expect(within(stuckRow()).queryByText("Off · not offered yet")).toBeNull();
    });

    it("saves Draft for a stuck run through the save bar", async () => {
      const calls = await show(undefined, json(200, { settings: { ...defaults, stuck_retry: "draft" } }));
      fireEvent.click(within(kind(stuckLabel)).getByRole("radio", { name: "Draft" }));
      expect(bar()?.textContent).toContain("Stuck on a fault that is not the run's Off → Draft");
      await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ ...defaults, stuck_retry: "draft", loaded: defaults });
    });

    it("reads a saved Draft and sets it back to Off", async () => {
      const calls = await show({ ...defaults, stuck_retry: "draft" }, json(200, { settings: defaults }));
      const stuck = within(kind(stuckLabel)).getAllByRole("radio");
      expect(stuck.map((o) => o.getAttribute("aria-checked"))).toEqual(["false", "true", "false"]);
      fireEvent.click(within(kind(stuckLabel)).getByRole("radio", { name: "Off" }));
      expect(bar()?.textContent).toContain("Stuck on a fault that is not the run's Draft → Off");
      await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ ...defaults, loaded: { ...defaults, stuck_retry: "draft" } });
    });

    it("saves Send for a stuck run through the save bar", async () => {
      const calls = await show({ ...defaults, stuck_retry: "draft" }, json(200, { settings: { ...defaults, stuck_retry: "send" } }));
      fireEvent.click(within(kind(stuckLabel)).getByRole("radio", { name: "Send" }));
      expect(bar()?.textContent).toContain("Stuck on a fault that is not the run's Draft → Send");
      await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ ...defaults, stuck_retry: "send", loaded: { ...defaults, stuck_retry: "draft" } });
    });

    it("shows a stored Send beside Off and Draft, so it can be set back", async () => {
      await show({ ...defaults, stuck_retry: "send" });
      const stuck = within(kind(stuckLabel)).getAllByRole("radio");
      expect(stuck.map((o) => o.textContent)).toEqual(["Off", "Draft", "Send"]);
      expect(stuck.map((o) => o.getAttribute("aria-checked"))).toEqual(["false", "false", "true"]);
    });

    it("keeps Off and Draft for a run that needs info and Off and Rule for a disputed finding", async () => {
      await show(undefined);
      expect(within(kind("Run needs info")).getAllByRole("radio").map((o) => o.textContent)).toEqual(["Off", "Draft"]);
      expect(within(kind("Disputed finding")).getAllByRole("radio").map((o) => o.textContent)).toEqual(["Off", "Rule"]);
    });
  });

  describe("Run the Director", () => {
    it("is on with Running and the green dot beside it when the Director is not paused", async () => {
      await show(defaults);
      expect(running().checked).toBe(true);
      const word = within(row(running())).getByText("Running");
      expect(word.className).not.toContain("text-(--set-warn)");
      expect(word.querySelector("[aria-hidden]")?.className).toContain("bg-(--set-ok)");
      expect(within(row(running())).queryByText("Paused")).toBeNull();
    });

    it("is off with an amber Paused and no dot beside it when the Director is paused", async () => {
      await show({ ...defaults, paused: true });
      expect(running().checked).toBe(false);
      const word = within(row(running())).getByText("Paused");
      expect(word.className).toContain("text-(--set-warn)");
      expect(word.querySelector("[aria-hidden]")).toBeNull();
      expect(within(row(running())).queryByText("Running")).toBeNull();
    });

    it("posts the saved values with paused true as soon as it is turned off, outside the save bar", async () => {
      const calls = await show({ ...defaults, answers_per_issue: 2 }, json(200, { settings: { ...defaults, answers_per_issue: 2, paused: true } }));
      fireEvent.click(running());
      expect(running().checked).toBe(false);
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0]).toEqual({ url: "/api/director/settings", method: "POST", body: { needs_info: "off", stuck_retry: "off", answers_per_issue: 2, paused: true, disputed_finding: "off", compact_at: 150000, days_kept: 7, loaded: { ...defaults, answers_per_issue: 2 } } });
      expect(bar()).toBeNull();
      await waitFor(() => expect(running().checked).toBe(false));
    });

    it("posts paused false when it is turned on, with the saved values, leaving an edit that waits in the save bar where it is", async () => {
      const calls = await show({ ...defaults, paused: true }, json(200, { settings: defaults }));
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      expect(bar()?.textContent).toContain("Answers per issue 1 → 2");
      fireEvent.click(running());
      expect(running().checked).toBe(true);
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ needs_info: "off", stuck_retry: "off", answers_per_issue: 1, paused: false, disputed_finding: "off", compact_at: 150000, days_kept: 7, loaded: { ...defaults, paused: true } });
      await waitFor(() => expect(running().checked).toBe(true));
      expect(answers().value).toBe("2");
      expect(bar()?.textContent).toContain("Answers per issue 1 → 2");
    });

    it("goes back and shows the error beside it when the save fails", async () => {
      await show(undefined, json(409, { error: "No coordinator is reachable, so the edit was not sent." }));
      fireEvent.click(running());
      await waitFor(() => expect(running().checked).toBe(true));
      const said = await screen.findByText("No coordinator is reachable, so the edit was not sent.");
      expect(row(running()).contains(said)).toBe(true);
    });

    it("clears the error once a later press saves", async () => {
      await show(undefined, json(409, { error: "No coordinator is reachable, so the edit was not sent." }), json(200, { settings: { ...defaults, paused: true } }));
      fireEvent.click(running());
      await screen.findByText("No coordinator is reachable, so the edit was not sent.");
      fireEvent.click(running());
      await waitFor(() => expect(screen.queryByText("No coordinator is reachable, so the edit was not sent.")).toBeNull());
      expect(running().checked).toBe(false);
    });
  });

  describe("the save bar", () => {
    it("holds a stepper edit until saved, then posts the four values with the ones it loaded", async () => {
      const calls = await show(undefined, json(200, { settings: { ...defaults, answers_per_issue: 3 } }));
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      expect(bar()?.textContent).toContain("1 change");
      expect(bar()?.textContent).toContain("Answers per issue 1 → 3");
      expect(row(answers()).getAttribute("data-changed")).toBe("true");
      expect(posted(calls)).toHaveLength(0);

      await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0]).toEqual({ url: "/api/director/settings", method: "POST", body: { needs_info: "off", stuck_retry: "off", answers_per_issue: 3, paused: false, disputed_finding: "off", compact_at: 150000, days_kept: 7, loaded: defaults } });
      await waitFor(() => expect(bar()).toBeNull());
      expect(answers().value).toBe("3");
    });

    it("keeps the stepper between 1 and 5", async () => {
      await show(undefined);
      fireEvent.click(screen.getByRole("button", { name: "Lower Answers per issue" }));
      expect(answers().value).toBe("1");
      expect(bar()).toBeNull();
      for (let i = 0; i < 6; i++) fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      expect(answers().value).toBe("5");
    });

    it("drops the edit from the bar when it is set back to the saved value", async () => {
      await show(undefined);
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      expect(bar()).not.toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Lower Answers per issue" }));
      expect(bar()).toBeNull();
    });

    it("discards the edit", async () => {
      await show(undefined);
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      fireEvent.click(within(bar()!).getByRole("button", { name: "Discard" }));
      expect(bar()).toBeNull();
      expect(answers().value).toBe("1");
    });
  });

  describe("one save at a time", () => {
    const pending = () => {
      let answer: (response: Response) => void = () => {};
      const promise = new Promise<Response>((resolve) => (answer = resolve));
      return { promise, answer: (response: Response) => act(async () => answer(response)) };
    };

    async function showWith(director: DirectorSettings | undefined, ...answers: (Response | Promise<Response>)[]) {
      const { calls } = fakeDaemon({ "GET /api/director/learnings": () => json(200, { learnings: [] }), "GET /api/director/counts": noCounts }, ...answers);
      const state = { ...emptyState, synced: true, settings: settings(director ? { director } : {}) };
      await renderApp(<SettingsDirector {...pageProps({ state })} />);
      await screen.findByRole("heading", { name: "Director" });
      return calls;
    }

    it("holds a Save pressed while Pause is saving until the pause lands, then keeps the pause", async () => {
      const first = pending();
      const calls = await showWith(undefined, first.promise, json(200, { settings: { ...defaults, answers_per_issue: 2, paused: true } }));
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      fireEvent.click(running());
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
      expect(posted(calls)).toHaveLength(1);

      await first.answer(json(200, { settings: { ...defaults, paused: true } }));
      await waitFor(() => expect(posted(calls)).toHaveLength(2));
      expect(posted(calls)[1].body).toEqual({ needs_info: "off", stuck_retry: "off", answers_per_issue: 2, paused: true, disputed_finding: "off", compact_at: 150000, days_kept: 7, loaded: { ...defaults, paused: true } });
      await waitFor(() => expect(bar()).toBeNull());
      expect(running().checked).toBe(false);
      expect(answers().value).toBe("2");
    });

    it("holds a Pause pressed while the bar is saving until the save lands, then keeps the saved count", async () => {
      const first = pending();
      const calls = await showWith(undefined, first.promise, json(200, { settings: { ...defaults, answers_per_issue: 3, paused: true } }));
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      fireEvent.click(running());
      expect(running().checked).toBe(false);
      expect(posted(calls)).toHaveLength(1);

      await first.answer(json(200, { settings: { ...defaults, answers_per_issue: 3 } }));
      await waitFor(() => expect(posted(calls)).toHaveLength(2));
      expect(posted(calls)[1].body).toEqual({ needs_info: "off", stuck_retry: "off", answers_per_issue: 3, paused: true, disputed_finding: "off", compact_at: 150000, days_kept: 7, loaded: { ...defaults, answers_per_issue: 3 } });
      await waitFor(() => expect(running().checked).toBe(false));
      expect(answers().value).toBe("3");
    });

    it("still sends a later press after an earlier save failed", async () => {
      const first = pending();
      const calls = await showWith(undefined, first.promise, json(200, { settings: { ...defaults, answers_per_issue: 2 } }));
      fireEvent.click(running());
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
      await first.answer(json(409, { error: "No coordinator is reachable, so the edit was not sent." }));
      await waitFor(() => expect(posted(calls)).toHaveLength(2));
      expect(posted(calls)[1].body).toEqual({ needs_info: "off", stuck_retry: "off", answers_per_issue: 2, paused: false, disputed_finding: "off", compact_at: 150000, days_kept: 7, loaded: defaults });
      await waitFor(() => expect(bar()).toBeNull());
      expect(running().checked).toBe(true);
    });
  });

  describe("a refusal", () => {
    it("shows a 422 beside the field it names and keeps the edit in the bar", async () => {
      const calls = await show(undefined, json(422, { error: "answers_per_issue takes a whole number from 1 to 5, not 2.5", field: "answers_per_issue" }));
      fireEvent.change(answers(), { target: { value: "2.5" } });
      await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
      const said = await screen.findAllByText("answers_per_issue takes a whole number from 1 to 5, not 2.5");
      expect(said.some((el) => row(answers()).contains(el))).toBe(true);
      expect(posted(calls)[0].body).toEqual({ needs_info: "off", stuck_retry: "off", answers_per_issue: 2.5, paused: false, disputed_finding: "off", compact_at: 150000, days_kept: 7, loaded: defaults });
      expect(bar()).not.toBeNull();
    });

    it("shows a refusal naming a kind beside that kind's row", async () => {
      await show(undefined, json(422, { error: "The draft is not built yet.", field: "needs_info" }));
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
      const said = await screen.findAllByText("The draft is not built yet.");
      expect(said.some((el) => row(kind("Run needs info")).contains(el))).toBe(true);
      expect(said.some((el) => row(answers()).contains(el))).toBe(false);
    });
  });

  describe("learnings", () => {
    type Held = { number: number; text: string };
    const demo = { id: "p1", name: "demo", repo: "/tmp/demo.git" };
    const other = { id: "p2", name: "other", repo: "/tmp/other.git" };

    async function open(projects: { id: string; name: string; repo: string }[], lists: Record<string, Held[]>, over: Parameters<typeof fakeDaemon>[0] = {}, learnings: SharedSettings["learnings"] = {}) {
      const daemon = fakeDaemon({
        "GET /api/director/learnings": (_init, url) => json(200, { learnings: lists[new URL(url, "http://x").searchParams.get("project") ?? ""] ?? [] }),
        "GET /api/director/counts": noCounts,
        ...over,
      });
      const state = { ...emptyState, synced: true, settings: settings({ projects, learnings }) };
      await renderApp(<SettingsDirector {...pageProps({ state })} />);
      await screen.findByRole("heading", { name: "Director" });
      return daemon;
    }

    const section = () => screen.findByRole("region", { name: "Learnings" });
    const rows = async () => within(await section()).queryAllByRole("listitem");
    const field = () => screen.getByRole("textbox", { name: "Learning" }) as HTMLTextAreaElement;
    const many = (n: number): Held[] => Array.from({ length: n }, (_, i) => ({ number: i + 1, text: `rule ${i + 1}` }));

    it("shows a select Project under the Run the Director switch when the fleet has two projects, and none with one", async () => {
      await open([demo, other], { p1: [], p2: [] });
      const select = screen.getByRole("combobox", { name: "Project" }) as HTMLSelectElement;
      expect(within(select).getAllByRole("option").map((o) => o.textContent)).toEqual(["demo", "other"]);
      expect(select.value).toBe("p1");
      expect(running().compareDocumentPosition(select) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    });

    it("hides the select with one project and chooses that project", async () => {
      const daemon = await open([demo], { p1: [{ number: 1, text: "Prefer small steps" }] });
      expect(screen.queryByRole("combobox", { name: "Project" })).toBeNull();
      await screen.findByText("Prefer small steps");
      expect(daemon.reads.some((c) => c.url === "/api/director/learnings?project=p1")).toBe(true);
    });

    it("omits the section when the fleet has no project", async () => {
      await open([], {});
      expect(screen.queryByRole("region", { name: "Learnings" })).toBeNull();
      expect(screen.queryByRole("combobox", { name: "Project" })).toBeNull();
    });

    it("sits between What it may answer and Limits", async () => {
      await open([demo], { p1: [] });
      const names = screen.getAllByRole("region").map((r) => r.getAttribute("aria-labelledby") && document.getElementById(r.getAttribute("aria-labelledby")!)?.textContent);
      expect(names.filter((n) => ["What it may answer", "Learnings", "Limits"].includes(n ?? ""))).toEqual(["What it may answer", "Learnings", "Limits"]);
    });

    it("loads the chosen project's list when the select changes", async () => {
      await open([demo, other], { p1: [{ number: 1, text: "demo rule" }], p2: [{ number: 4, text: "other rule" }] });
      await screen.findByText("demo rule");
      fireEvent.change(screen.getByRole("combobox", { name: "Project" }), { target: { value: "p2" } });
      await screen.findByText("other rule");
      expect(screen.queryByText("demo rule")).toBeNull();
    });

    it("lists a removed project that still holds learnings in the select, marked removed, with Discard but no Add or Edit", async () => {
      const lists: Record<string, Held[]> = { p1: [], gone: [{ number: 2, text: "old rule" }] };
      const daemon = await open([demo], lists, {
        "POST /api/director/learnings/:project/:n/remove": () => {
          lists.gone = [];
          return json(200, {});
        },
      }, { gone: { 2: { text: "old rule" } } });
      const select = screen.getByRole("combobox", { name: "Project" }) as HTMLSelectElement;
      expect(within(select).getAllByRole("option").map((o) => o.textContent)).toEqual(["demo", "gone (removed)"]);
      fireEvent.change(select, { target: { value: "gone" } });
      await screen.findByText("old rule");
      const [row] = await rows();
      expect(within(row).queryByRole("button", { name: "Edit" })).toBeNull();
      expect(within(await section()).queryByRole("button", { name: "Add a learning" })).toBeNull();
      fireEvent.click(within(row).getByRole("button", { name: "Discard" }));
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Discard learning" })));
      await waitFor(() => expect(screen.queryByText("old rule")).toBeNull());
      expect(daemon.reads.find((c) => c.method === "POST")?.url).toBe("/api/director/learnings/gone/2/remove");
    });

    it("leaves out a removed project whose learnings are all gone", async () => {
      await open([demo], { p1: [] }, {}, { gone: {} });
      expect(screen.queryByRole("combobox", { name: "Project" })).toBeNull();
    });

    it("lists each learning with its number and text, highest first, under the count line", async () => {
      await open([demo], { p1: [{ number: 1, text: "first rule" }, { number: 3, text: "third rule" }] });
      const box = await section();
      await within(box).findByText("third rule");
      expect(within(box).getByText("2 learnings · you wrote each one")).toBeDefined();
      const items = await rows();
      expect(items).toHaveLength(2);
      expect(items[0].textContent).toContain("3");
      expect(items[0].textContent).toContain("third rule");
      expect(items[1].textContent).toContain("first rule");
      expect(within(items[0]).getByRole("button", { name: "Edit" })).toBeDefined();
      expect(within(items[0]).getByRole("button", { name: "Discard" })).toBeDefined();
    });

    it("says 1 learning for one", async () => {
      await open([demo], { p1: [{ number: 1, text: "only rule" }] });
      expect(await within(await section()).findByText("1 learning · you wrote each one")).toBeDefined();
    });

    it("says what an empty list is", async () => {
      await open([demo], { p1: [] });
      expect(await screen.findByText("No learnings yet. Add one, or add one after you edit an answer.")).toBeDefined();
    });

    it("adds a learning through its route and reloads the list", async () => {
      const lists: Record<string, Held[]> = { p1: [] };
      const daemon = await open([demo], lists, {
        "POST /api/director/learnings": (init) => {
          const { text } = JSON.parse(init.body as string);
          lists.p1 = [{ number: 1, text }];
          return json(200, { number: 1 });
        },
      });
      await screen.findByText("No learnings yet. Add one, or add one after you edit an answer.");
      fireEvent.click(screen.getByRole("button", { name: "Add a learning" }));
      fireEvent.change(field(), { target: { value: "Ask before adding a dependency" } });
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Save" })));
      await screen.findByText("Ask before adding a dependency");
      expect(daemon.reads.find((c) => c.method === "POST")?.body).toEqual({ project: "p1", text: "Ask before adding a dependency", id: expect.stringMatching(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/) });
      expect(screen.queryByRole("textbox", { name: "Learning" })).toBeNull();
      expect(bar()).toBeNull();
    });

    it("sends a Save pressed again after a failed add under the same id, reloads the list after the failure, and sends changed text under a new id", async () => {
      const answers = [json(504, { error: "the acting machine did not answer" }), json(504, { error: "the acting machine did not answer" }), json(200, { number: 1 })];
      const lists: Record<string, Held[]> = { p1: [] };
      const daemon = await open([demo], lists, {
        "POST /api/director/learnings": (init) => {
          const answer = answers.shift() ?? json(500, {});
          if (answer.status === 200) lists.p1 = [{ number: 1, text: JSON.parse(init.body as string).text }];
          return answer;
        },
      });
      const loads = () => daemon.reads.filter((c) => c.method === "GET" && c.url.startsWith("/api/director/learnings")).length;
      fireEvent.click(await screen.findByRole("button", { name: "Add a learning" }));
      fireEvent.change(field(), { target: { value: "Read the whole thread" } });
      const before = loads();
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Save" })));
      await screen.findByText("the acting machine did not answer");
      await waitFor(() => expect(loads()).toBeGreaterThan(before));
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Save" })));
      await waitFor(() => expect(posted(daemon.reads)).toHaveLength(2));
      fireEvent.change(field(), { target: { value: "Read the whole issue" } });
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Save" })));
      await screen.findByText("Read the whole issue");
      const ids = posted(daemon.reads).map((c) => (c.body as { id: string }).id);
      expect(ids).toHaveLength(3);
      expect(ids[1]).toBe(ids[0]);
      expect(ids[2]).not.toBe(ids[0]);
    });

    it("sends a Save pressed again after a refused add under a new id", async () => {
      const answers = [json(500, { error: "could not store it" }), json(200, { number: 1 })];
      const lists: Record<string, Held[]> = { p1: [] };
      const daemon = await open([demo], lists, {
        "POST /api/director/learnings": (init) => {
          const answer = answers.shift() ?? json(500, {});
          if (answer.status === 200) lists.p1 = [{ number: 1, text: JSON.parse(init.body as string).text }];
          return answer;
        },
      });
      fireEvent.click(await screen.findByRole("button", { name: "Add a learning" }));
      fireEvent.change(field(), { target: { value: "Read the whole thread" } });
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Save" })));
      await screen.findByText("could not store it");
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Save" })));
      await screen.findByText("Read the whole thread");
      const ids = posted(daemon.reads).map((c) => (c.body as { id: string }).id);
      expect(ids).toHaveLength(2);
      expect(ids[1]).not.toBe(ids[0]);
    });

    it("cancels an add without calling a route", async () => {
      const daemon = await open([demo], { p1: [] });
      fireEvent.click(await screen.findByRole("button", { name: "Add a learning" }));
      fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
      expect(screen.queryByRole("textbox", { name: "Learning" })).toBeNull();
      expect(daemon.reads.filter((c) => c.method === "POST")).toHaveLength(0);
    });

    it("shows a 422 on add beside the field and keeps the text", async () => {
      await open([demo], { p1: [] }, { "POST /api/director/learnings": () => json(422, { error: "text takes 1 to 500 characters", field: "text" }) });
      fireEvent.click(await screen.findByRole("button", { name: "Add a learning" }));
      fireEvent.change(field(), { target: { value: "x" } });
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Save" })));
      const said = await screen.findByText("text takes 1 to 500 characters");
      expect(said.parentElement?.contains(field())).toBe(true);
      expect(field().value).toBe("x");
    });

    it("turns a row into the field to edit, and saves its text through the route", async () => {
      const lists: Record<string, Held[]> = { p1: [{ number: 2, text: "old text" }] };
      const daemon = await open([demo], lists, {
        "POST /api/director/learnings/:project/:n": (init) => {
          lists.p1 = [{ number: 2, text: JSON.parse(init.body as string).text }];
          return json(200, {});
        },
      });
      await screen.findByText("old text");
      fireEvent.click(screen.getByRole("button", { name: "Edit" }));
      expect(field().value).toBe("old text");
      fireEvent.change(field(), { target: { value: "new text" } });
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Save" })));
      await screen.findByText("new text");
      const call = daemon.reads.find((c) => c.method === "POST")!;
      expect(call.url).toBe("/api/director/learnings/p1/2");
      expect(call.body).toEqual({ text: "new text" });
      expect(screen.queryByText("old text")).toBeNull();
    });

    it("shows a 422 on edit beside the field", async () => {
      await open([demo], { p1: [{ number: 2, text: "old text" }] }, { "POST /api/director/learnings/:project/:n": () => json(422, { error: "text takes 1 to 500 characters", field: "text" }) });
      await screen.findByText("old text");
      fireEvent.click(screen.getByRole("button", { name: "Edit" }));
      fireEvent.change(field(), { target: { value: "" } });
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Save" })));
      const said = await screen.findByText("text takes 1 to 500 characters");
      expect(said.parentElement?.contains(field())).toBe(true);
    });

    it("asks once before discarding, focuses Cancel, keeps the learning on Cancel and removes it on confirm", async () => {
      const lists: Record<string, Held[]> = { p1: [{ number: 5, text: "to go" }] };
      const daemon = await open([demo], lists, {
        "POST /api/director/learnings/:project/:n/remove": () => {
          lists.p1 = [];
          return json(200, {});
        },
      });
      await screen.findByText("to go");
      fireEvent.click(screen.getByRole("button", { name: "Discard" }));
      expect(screen.getByText("Discard learning 5? Drafts that used it keep its text.")).toBeDefined();
      const cancel = screen.getByRole("button", { name: "Cancel" });
      expect(document.activeElement).toBe(cancel);
      fireEvent.click(cancel);
      expect(screen.getByText("to go")).toBeDefined();
      expect(daemon.reads.filter((c) => c.method === "POST")).toHaveLength(0);
      fireEvent.click(screen.getByRole("button", { name: "Discard" }));
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Discard learning" })));
      await screen.findByText("No learnings yet. Add one, or add one after you edit an answer.");
      expect(daemon.reads.find((c) => c.method === "POST")?.url).toBe("/api/director/learnings/p1/5/remove");
    });

    it("shows the 20 highest numbers and an N more control that reveals the rest", async () => {
      await open([demo], { p1: many(25) });
      await screen.findByText("rule 25");
      expect(await rows()).toHaveLength(20);
      expect(screen.getByText("rule 6")).toBeDefined();
      expect(screen.queryByText("rule 5")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "5 more" }));
      expect(await rows()).toHaveLength(25);
      expect(screen.getByText("rule 1")).toBeDefined();
      expect(screen.queryByRole("button", { name: "5 more" })).toBeNull();
    });
  });
});

describe("director defaults", () => {
  const useDefault = (label: string) => screen.queryByRole("button", { name: `Use default for ${label}` });
  const stuckLabel = "Stuck on a fault that is not the run's";
  const rowOf = (label: string) => row(screen.getAllByText(label).find((el) => el.closest("[data-row]"))!);
  const helpOf = (label: string) => within(rowOf(label)).getByText(/^Default: /).parentElement!.textContent!.trim();

  it("ends Answers per issue's help with Default: 1 and each mode shown as buttons with Default: Off", async () => {
    await show(undefined);
    expect(helpOf("Answers per issue")).toBe("A run that stops again after the Director answered goes to you. Default: 1");
    expect(helpOf("Run needs info")).toBe("The run asked questions before building. Default: Off");
    expect(helpOf("Disputed finding").endsWith("Default: Off")).toBe(true);
  });

  it("ends a stuck run's help with Default: Off and offers no Use default while it is Off, and none for Run the Director", async () => {
    await show(undefined);
    expect(helpOf(stuckLabel)).toBe("A server error from the model, or a required check that is red on main too. The factory writes the retry itself. Default: Off");
    expect(useDefault(stuckLabel)).toBeNull();
    expect(within(row(running())).queryByText(/Default:/)).toBeNull();
    expect(within(row(running())).queryByRole("button", { name: /Use default/ })).toBeNull();
  });

  it("offers no Use default while every field is at its default, Run the Director included when paused", async () => {
    await show({ ...defaults, paused: true });
    expect(screen.queryAllByRole("button", { name: /Use default/ })).toHaveLength(0);
  });

  it("offers Use default beside each field that differs, and pressing it adds one change and sends nothing", async () => {
    const calls = await show({ ...defaults, needs_info: "draft", answers_per_issue: 3, disputed_finding: "rule" }, json(200, { settings: { ...defaults, needs_info: "draft", disputed_finding: "rule" } }));
    expect(screen.getAllByRole("button", { name: /^Use default/ }).map((b) => b.getAttribute("aria-label"))).toEqual(["Use default for Run needs info", "Use default for Disputed finding", "Use default for Answers per issue"]);
    expect(useDefault("Answers per issue")?.textContent).toBe("Use default");
    fireEvent.click(useDefault("Answers per issue")!);
    expect(bar()?.textContent).toContain("1 change");
    expect(bar()?.textContent).toContain("Answers per issue 3 → 1");
    expect(answers().value).toBe("1");
    expect(useDefault("Answers per issue")).toBeNull();
    expect(posted(calls)).toHaveLength(0);
    fireEvent.click(useDefault("Disputed finding")!);
    expect(bar()?.textContent).toContain("2 changes");
    expect(bar()?.textContent).toContain("Disputed finding Rule → Off");
    expect(within(kind("Disputed finding")).getByRole("radio", { name: "Off" }).getAttribute("aria-checked")).toBe("true");
    expect(posted(calls)).toHaveLength(0);
  });

  it("shows Default: Off and Use default for a stuck run stored as something other than Off, since it keeps its buttons", async () => {
    await show({ ...defaults, stuck_retry: "draft" });
    expect(helpOf(stuckLabel).endsWith("Default: Off")).toBe(true);
    fireEvent.click(useDefault(stuckLabel)!);
    expect(bar()?.textContent).toContain("1 change");
    expect(bar()?.textContent).toContain("Stuck on a fault that is not the run's Draft → Off");
  });
});

describe("the Director's thread", () => {
  const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
  const save = () => act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
  const helpOf = (el: HTMLElement) => within(row(el)).getByText(/^Default: /).parentElement!.textContent!.trim();

  it("shows Compact at and Days kept after Answers per issue, each with its help and default", async () => {
    await show(undefined);
    const limits = screen.getByRole("region", { name: "Limits" });
    expect(within(limits).getAllByRole("spinbutton")).toEqual([answers(), compactAt(), daysKept()]);
    expect(compactAt().value).toBe("150000");
    expect(daysKept().value).toBe("7");
    expect(helpOf(compactAt())).toBe("The Director's conversation is built again from its records when it reaches this many tokens. Default: 150000");
    expect(helpOf(daysKept())).toBe("Events older than this are summarised by a hand-off, then discarded. Default: 7");
    expect(screen.queryAllByRole("button", { name: /^Use default/ })).toHaveLength(0);
  });

  it("says of no setting that it has no effect yet", async () => {
    await show(undefined);
    expect(daysKept()).toBeDefined();
    expect(screen.queryAllByText(/no effect/)).toHaveLength(0);
  });

  it("shows both defaults for a copy written before they existed, with nothing to save", async () => {
    await show({ needs_info: "draft", stuck_retry: "off", answers_per_issue: 2, paused: false });
    expect(compactAt().value).toBe("150000");
    expect(daysKept().value).toBe("7");
    expect(bar()).toBeNull();
  });

  it("makes the field of Compact at wide enough for the value it holds", async () => {
    await show(undefined);
    expect(compactAt().style.width).toBe("8ch");
    fireEvent.change(compactAt(), { target: { value: "20" } });
    expect(compactAt().style.width).toBe("4ch");
  });

  it("saves Compact at in steps of 10000", async () => {
    const calls = await show(undefined, json(200, { settings: { ...defaults, compact_at: 170000 } }));
    press("Raise Compact at");
    press("Raise Compact at");
    expect(bar()?.textContent).toContain("Compact at 150000 → 170000");
    expect(row(compactAt()).getAttribute("data-changed")).toBe("true");
    await save();
    await waitFor(() => expect(posted(calls)).toHaveLength(1));
    expect(posted(calls)[0].body).toEqual({ ...defaults, compact_at: 170000, loaded: defaults });
    await waitFor(() => expect(bar()).toBeNull());
    expect(compactAt().value).toBe("170000");
  });

  it("saves Days kept in steps of 1", async () => {
    const calls = await show(undefined, json(200, { settings: { ...defaults, days_kept: 6 } }));
    press("Lower Days kept");
    expect(bar()?.textContent).toContain("Days kept 7 → 6");
    await save();
    await waitFor(() => expect(posted(calls)).toHaveLength(1));
    expect(posted(calls)[0].body).toEqual({ ...defaults, days_kept: 6, loaded: defaults });
    await waitFor(() => expect(bar()).toBeNull());
    expect(daysKept().value).toBe("6");
  });

  it("offers Use default beside each that differs, and pressing it adds the default as a change", async () => {
    const calls = await show({ ...defaults, compact_at: 90000, days_kept: 14 });
    press("Use default for Compact at");
    expect(compactAt().value).toBe("150000");
    expect(bar()?.textContent).toContain("Compact at 90000 → 150000");
    press("Use default for Days kept");
    expect(daysKept().value).toBe("7");
    expect(bar()?.textContent).toContain("Days kept 14 → 7");
    expect(screen.queryAllByRole("button", { name: /^Use default/ })).toHaveLength(0);
    expect(posted(calls)).toHaveLength(0);
  });

  it("keeps the steppers from 50000 to 500000 and from 1 to 14", async () => {
    await show({ ...defaults, compact_at: 60000, days_kept: 2 });
    for (let i = 0; i < 3; i++) press("Lower Compact at");
    expect(compactAt().value).toBe("50000");
    for (let i = 0; i < 3; i++) press("Lower Days kept");
    expect(daysKept().value).toBe("1");
    for (let i = 0; i < 47; i++) press("Raise Compact at");
    expect(compactAt().value).toBe("500000");
    for (let i = 0; i < 15; i++) press("Raise Days kept");
    expect(daysKept().value).toBe("14");
  });

  it.each(["", "45000", "50001", "4"])("lowers Compact at to no less than 50000 from a typed %j", async (typed) => {
    await show({ ...defaults, compact_at: 50000 });
    fireEvent.change(compactAt(), { target: { value: typed } });
    expect(compactAt().value).toBe(typed);
    press("Lower Compact at");
    expect(compactAt().value).toBe("50000");
  });

  it("takes Compact at typed a digit at a time", async () => {
    await show(undefined);
    for (const typed of ["", "2", "20", "200", "2000", "20000", "200000"]) {
      fireEvent.change(compactAt(), { target: { value: typed } });
      expect(compactAt().value).toBe(typed);
    }
    expect(bar()?.textContent).toContain("Compact at 150000 → 200000");
  });

  it("shows a refusal beside the field it names", async () => {
    const said = "compact_at takes a whole number of tokens from 50000 to 500000, not 2000";
    const calls = await show(undefined, json(422, { error: said, field: "compact_at" }));
    fireEvent.change(compactAt(), { target: { value: "2000" } });
    await save();
    const shown = await screen.findAllByText(said);
    expect(shown.some((el) => row(compactAt()).contains(el))).toBe(true);
    expect(posted(calls)[0].body).toEqual({ ...defaults, compact_at: 2000, loaded: defaults });
  });
});

describe("director setting access", () => {
  const PEER = "machine-2";
  const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
  const reason = `A Director setting can be edited once the acting coordinator speaks protocol ${DIRECTOR_SETTINGS_SINCE}`;

  async function behind(coordinator: number) {
    const calls = fakeDaemon({ "GET /api/director/counts": noCounts }, json(200, defaults)).calls;
    const state = { ...emptyState, synced: true, settings: settings(), protocol: 33, protocols: { [PEER]: coordinator } };
    await renderApp(<SettingsDirector {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />);
    await screen.findByRole("heading", { name: "Director" });
    return calls;
  }

  describe("a coordinator change before Save", () => {
    async function acting(...answers: (Response | Promise<Response>)[]) {
      const { calls } = fakeDaemon({ "GET /api/director/learnings": () => json(200, { learnings: [] }), "GET /api/director/counts": noCounts }, ...answers);
      let set: (speaks: number) => void = () => {};
      function Page() {
        const [speaks, setSpeaks] = useState(DIRECTOR_SETTINGS_SINCE);
        useEffect(() => {
          set = setSpeaks;
        }, []);
        const [held] = useState(() => settings({ director: { ...defaults, paused: true } }));
        const state = { ...emptyState, synced: true, settings: held, protocol: 33, protocols: { [PEER]: speaks } };
        return <SettingsDirector {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />;
      }
      await renderApp(<Page />);
      await screen.findByRole("heading", { name: "Director" });
      return { calls, speaks: (speaks: number) => act(async () => set(speaks)) };
    }
    const unsent = "The acting coordinator is too old, so the edit was not sent.";
    const press = (name: RegExp) => act(async () => fireEvent.click(within(bar()!).getByRole("button", { name })));

    it("keeps the edit but cannot save it while the coordinator is too old, and saves it once when support is back", async () => {
      const mine: DirectorSettings = { ...defaults, answers_per_issue: 2, paused: true };
      const { calls, speaks } = await acting(json(200, { settings: mine }));
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      await speaks(DIRECTOR_SETTINGS_SINCE - 1);
      expect(answers().value).toBe("2");
      expect(answers().matches(":disabled")).toBe(true);
      expect(within(bar()!).getByText(reason)).toBeDefined();
      await press(/^Save/);
      expect(posted(calls)).toEqual([]);

      await speaks(DIRECTOR_SETTINGS_SINCE);
      expect(screen.queryByText(reason)).toBeNull();
      await press(/^Save/);
      await waitFor(() => expect(bar()).toBeNull());
      expect(posted(calls).map((c) => c.body)).toEqual([{ ...mine, loaded: { ...defaults, paused: true } }]);
      expect(answers().value).toBe("2");
    });

    it("discards the edit while locked and sends nothing", async () => {
      const { calls, speaks } = await acting();
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      await speaks(DIRECTOR_SETTINGS_SINCE - 1);
      await press(/^Discard$/);
      expect(bar()).toBeNull();
      expect(answers().value).toBe("1");
      expect(posted(calls)).toEqual([]);
    });

    it("does not send a Save that was waiting for Pause when the lock came, and saves it once when support is back", async () => {
      const mine: DirectorSettings = { ...defaults, answers_per_issue: 2 };
      let answer: (response: Response) => void = () => {};
      const { calls, speaks } = await acting(new Promise<Response>((resolve) => (answer = resolve)), json(200, { settings: mine }));
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      fireEvent.click(running());
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      await press(/^Save/);
      await speaks(DIRECTOR_SETTINGS_SINCE - 1);
      await act(async () => answer(json(200, { settings: defaults })));
      expect(posted(calls)).toHaveLength(1);
      expect(running().checked).toBe(true);
      expect(answers().value).toBe("2");
      expect(within(bar()!).getByText(reason)).toBeDefined();
      expect(within(bar()!).getByRole("alert").textContent).toBe(unsent);

      await speaks(DIRECTOR_SETTINGS_SINCE);
      await press(/^Save/);
      await waitFor(() => expect(bar()).toBeNull());
      expect(posted(calls).map((c) => c.body)).toEqual([
        { ...defaults, loaded: { ...defaults, paused: true } },
        { ...mine, loaded: defaults },
      ]);
    });

    it("does not send a Pause that was waiting for a Save when the lock came, and says so on its row", async () => {
      const mine: DirectorSettings = { ...defaults, answers_per_issue: 2, paused: true };
      let answer: (response: Response) => void = () => {};
      const { calls, speaks } = await acting(new Promise<Response>((resolve) => (answer = resolve)));
      fireEvent.click(screen.getByRole("button", { name: "Raise Answers per issue" }));
      await press(/^Save/);
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      fireEvent.click(running());
      await speaks(DIRECTOR_SETTINGS_SINCE - 1);
      await act(async () => answer(json(200, { settings: mine })));
      expect(posted(calls)).toHaveLength(1);
      expect(bar()).toBeNull();
      expect(answers().value).toBe("2");
      expect(running().checked).toBe(false);
      expect(within(row(running())).getByRole("alert").textContent).toBe(unsent);
    });
  });

  it("disables Run the Director and says why on its row when the acting coordinator is too old, and a click sends nothing", async () => {
    const calls = await behind(DIRECTOR_SETTINGS_SINCE - 1);
    expect(running().disabled).toBe(true);
    expect(within(row(running())).getByText(reason)).toBeDefined();
    fireEvent.click(running());
    await act(async () => {});
    expect(posted(calls)).toEqual([]);
  });

  it("disables each mode and each limit too, each row saying why", async () => {
    await behind(DIRECTOR_SETTINGS_SINCE - 1);
    for (const button of within(kind("Run needs info")).getAllByRole("radio")) expect((button as HTMLButtonElement).disabled).toBe(true);
    expect(within(row(kind("Run needs info"))).getByText(reason)).toBeDefined();
    for (const limit of [answers(), compactAt(), daysKept()]) {
      expect(limit.matches(":disabled")).toBe(true);
      expect(within(row(limit)).getByText(reason)).toBeDefined();
    }
    fireEvent.click(within(kind("Run needs info")).getByRole("radio", { name: "Draft" }));
    expect(bar()).toBeNull();
  });

  it("keeps no draft when Answers per issue is typed into while the acting coordinator is too old", async () => {
    await behind(DIRECTOR_SETTINGS_SINCE - 1);
    fireEvent.change(answers(), { target: { value: "4" } });
    expect(bar()).toBeNull();
  });

  it("leaves Run the Director editable when the acting coordinator speaks the Director's protocol", async () => {
    await behind(DIRECTOR_SETTINGS_SINCE);
    expect(running().disabled).toBe(false);
    expect(screen.queryByText(reason)).toBeNull();
  });
});

describe("learning access", () => {
  const PEER = "machine-2";
  const demo = { id: "p1", name: "demo", repo: "/tmp/demo.git" };
  const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
  const reason = `A learning can be edited once the acting coordinator speaks protocol ${LEARNINGS_SINCE}`;
  const section = () => screen.findByRole("region", { name: "Learnings" });
  const named = (region: HTMLElement, name: string) => within(region).getByRole("button", { name }) as HTMLButtonElement;

  async function behind(coordinator: number) {
    const daemon = fakeDaemon({ "GET /api/director/learnings": () => json(200, { learnings: [{ number: 1, text: "Prefer small steps" }] }), "GET /api/director/counts": noCounts });
    const state = { ...emptyState, synced: true, settings: settings({ projects: [demo] }), protocol: LEARNINGS_SINCE, protocols: { [PEER]: coordinator } };
    await renderApp(<SettingsDirector {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />);
    await screen.findByText("Prefer small steps");
    return daemon;
  }

  it("disables Add a learning, Edit and Discard and says why in the section when the acting coordinator is too old for learnings, and a click sends nothing", async () => {
    const daemon = await behind(LEARNINGS_SINCE - 1);
    const learnings = await section();
    for (const name of ["Add a learning", "Edit", "Discard"]) expect(named(learnings, name).disabled).toBe(true);
    expect(within(learnings).getByText(reason)).toBeDefined();
    for (const name of ["Add a learning", "Edit", "Discard"]) fireEvent.click(named(learnings, name));
    await act(async () => {});
    expect(screen.queryByRole("textbox", { name: "Learning" })).toBeNull();
    expect(within(learnings).queryByRole("button", { name: "Discard learning" })).toBeNull();
    expect(daemon.calls.filter((c) => c.method !== "GET")).toEqual([]);
  });

  it("leaves the Director rows editable when only learnings are out of the coordinator's reach", async () => {
    await behind(LEARNINGS_SINCE - 1);
    expect(running().disabled).toBe(false);
  });

  it("leaves the learnings editable when the acting coordinator speaks the learnings protocol", async () => {
    await behind(LEARNINGS_SINCE);
    const learnings = await section();
    for (const name of ["Add a learning", "Edit", "Discard"]) expect(named(learnings, name).disabled).toBe(false);
    expect(screen.queryByText(reason)).toBeNull();
  });
});

describe("director counts", () => {
  type Count = { decided: number; unchanged: number };
  const demo = { id: "p1", name: "demo", repo: "/tmp/demo.git" };
  const other = { id: "p2", name: "other", repo: "/tmp/other.git" };
  const stuckLabel = "Stuck on a fault that is not the run's";
  const of = (decided: number, unchanged: number): Count => ({ decided, unchanged });
  const kindRow = (label: string) => row(within(screen.getByRole("region", { name: "What it may answer" })).getByText(label));
  const barOf = (label: string) => kindRow(label).querySelector("[data-count-bar]") as HTMLElement | null;

  async function open(counts: Record<string, { needs_info: Count; stuck_retry: Count }>, projects = [demo], learnings: SharedSettings["learnings"] = {}, director?: DirectorSettings, ...answers: Response[]) {
    const daemon = fakeDaemon(
      {
        "GET /api/director/learnings": (_init, url) => json(200, { learnings: new URL(url, "http://x").searchParams.get("project") === "gone" ? [{ number: 2, text: "old rule" }] : [] }),
        "GET /api/director/counts": (_init, url) => {
          const held = counts[new URL(url, "http://x").searchParams.get("project") ?? ""];
          return held ? json(200, held) : json(404, { error: "no project here" });
        },
      },
      ...answers,
    );
    const state = { ...emptyState, synced: true, settings: settings({ projects, learnings, ...(director ? { director } : {}) }) };
    await renderApp(<SettingsDirector {...pageProps({ state })} />);
    await screen.findByRole("heading", { name: "Director" });
    return daemon;
  }

  it("reads N of last M sent unchanged beside each kind, from the project's counts", async () => {
    const daemon = await open({ p1: { needs_info: of(3, 2), stuck_retry: of(20, 7) } });
    expect(await within(kindRow("Run needs info")).findByText("2 of last 3 sent unchanged")).toBeDefined();
    expect(within(kindRow(stuckLabel)).getByText("7 of last 20 sent unchanged")).toBeDefined();
    expect(daemon.reads.some((c) => c.url === "/api/director/counts?project=p1")).toBe(true);
  });

  it("fills a thin bar to N of M, hidden from a screen reader, which reads the same words as the line", async () => {
    await open({ p1: { needs_info: of(3, 2), stuck_retry: of(4, 0) } });
    const line = await within(kindRow("Run needs info")).findByText("2 of last 3 sent unchanged");
    expect(line.closest("[aria-hidden=true]")).toBeNull();
    const bar = barOf("Run needs info")!;
    expect(bar.getAttribute("aria-hidden")).toBe("true");
    expect(parseFloat((bar.firstElementChild as HTMLElement).style.width)).toBeCloseTo((2 / 3) * 100, 3);
    expect((barOf(stuckLabel)!.firstElementChild as HTMLElement).style.width).toBe("0%");
  });

  it("reads no drafts decided yet, with no bar, for a kind with no decided draft", async () => {
    await open({ p1: { needs_info: of(0, 0), stuck_retry: of(1, 1) } });
    expect(await within(kindRow("Run needs info")).findByText("no drafts decided yet")).toBeDefined();
    expect(barOf("Run needs info")).toBeNull();
    expect(within(kindRow(stuckLabel)).getByText("1 of last 1 sent unchanged")).toBeDefined();
    expect((barOf(stuckLabel)!.firstElementChild as HTMLElement).style.width).toBe("100%");
  });

  it("puts no count beside Disputed finding", async () => {
    await open({ p1: { needs_info: of(3, 2), stuck_retry: of(3, 2) } });
    await within(kindRow("Run needs info")).findByText("2 of last 3 sent unchanged");
    expect(within(row(kind("Disputed finding"))).queryByText(/sent unchanged|no drafts decided yet/)).toBeNull();
  });

  it("follows the project chosen in the Project select", async () => {
    const daemon = await open({ p1: { needs_info: of(3, 2), stuck_retry: of(0, 0) }, p2: { needs_info: of(5, 1), stuck_retry: of(2, 2) } }, [demo, other]);
    await within(kindRow("Run needs info")).findByText("2 of last 3 sent unchanged");
    fireEvent.change(screen.getByRole("combobox", { name: "Project" }), { target: { value: "p2" } });
    expect(await within(kindRow("Run needs info")).findByText("1 of last 5 sent unchanged")).toBeDefined();
    expect(within(kindRow(stuckLabel)).getByText("2 of last 2 sent unchanged")).toBeDefined();
    expect(screen.queryByText("2 of last 3 sent unchanged")).toBeNull();
    expect(daemon.reads.some((c) => c.url === "/api/director/counts?project=p2")).toBe(true);
  });

  it("asks no counts for a removed project and shows none for it", async () => {
    const daemon = await open({ p1: { needs_info: of(3, 2), stuck_retry: of(3, 2) } }, [demo], { gone: { 2: { text: "old rule" } } });
    await within(kindRow("Run needs info")).findByText("2 of last 3 sent unchanged");
    fireEvent.change(screen.getByRole("combobox", { name: "Project" }), { target: { value: "gone" } });
    await screen.findByText("old rule");
    expect(screen.queryByText(/sent unchanged|no drafts decided yet/)).toBeNull();
    expect(daemon.reads.some((c) => c.url.startsWith("/api/director/counts?project=gone"))).toBe(false);
  });

  it("disables no mode and hides none when nothing of 20 was sent unchanged, and Draft still saves", async () => {
    const calls = (await open({ p1: { needs_info: of(20, 0), stuck_retry: of(20, 0) } }, [demo], {}, defaults, json(200, { settings: { ...defaults, needs_info: "draft" } }))).calls;
    await within(kindRow("Run needs info")).findByText("0 of last 20 sent unchanged");
    const modes = within(kind("Run needs info")).getAllByRole("radio") as HTMLButtonElement[];
    expect(modes.map((m) => m.textContent)).toEqual(["Off", "Draft"]);
    expect(modes.every((m) => !m.disabled && !m.closest("fieldset")?.disabled)).toBe(true);
    fireEvent.click(within(kind("Run needs info")).getByRole("radio", { name: "Draft" }));
    await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
    await waitFor(() => expect(posted(calls)).toHaveLength(1));
    expect(posted(calls)[0].body).toEqual({ ...defaults, needs_info: "draft", loaded: defaults });
  });

  it("leaves Send enabled for a stuck run when nothing of 20 was sent unchanged, and it saves", async () => {
    const calls = (await open({ p1: { needs_info: of(20, 0), stuck_retry: of(20, 0) } }, [demo], {}, defaults, json(200, { settings: { ...defaults, stuck_retry: "send" } }))).calls;
    await within(kindRow(stuckLabel)).findByText("0 of last 20 sent unchanged");
    const send = within(kind(stuckLabel)).getByRole("radio", { name: "Send" }) as HTMLButtonElement;
    expect(send.disabled || send.closest("fieldset")?.disabled).toBe(false);
    fireEvent.click(send);
    await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
    await waitFor(() => expect(posted(calls)).toHaveLength(1));
    expect(posted(calls)[0].body).toEqual({ ...defaults, stuck_retry: "send", loaded: defaults });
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
    fakeDaemon({ "GET /api/director/learnings": () => json(200, { learnings: [] }), "GET /api/director/counts": noCounts });
    const state = { ...emptyState, synced: true, settings: settings({ director: defaults }) };
    const view = await renderApp(<SettingsDirector {...pageProps({ state })} />, href);
    await screen.findByRole("heading", { name: "Director" });
    return view;
  }

  const controlFor: Record<string, () => HTMLElement> = {
    paused: running,
    needs_info: () => kind("Run needs info"),
    stuck_retry: () => kind("Stuck on a fault that is not the run's"),
    disputed_finding: () => kind("Disputed finding"),
    answers_per_issue: answers,
    compact_at: compactAt,
    days_kept: daysKept,
  };

  it("lands on each Director field the jump palette finds, with its control focused", async () => {
    const found = settingsToFind({ machines: [], notify: { cards: true, desktop: false, away: true }, desktop: "ask", theme: "dark" }).filter((s) => s.where === "Director");
    expect(found.map((s) => s.href.split("#")[1])).toEqual(Object.keys(controlFor));
    for (const setting of found) {
      const view = await open(setting.href);
      const control = controlFor[setting.href.split("#")[1]]();
      await waitFor(() => expect(control.contains(document.activeElement)).toBe(true));
      view.unmount();
    }
  });

  it("scrolls the Disputed finding row into view and lights it once", async () => {
    const scrolled = vi.fn();
    const lit = vi.fn();
    Element.prototype.scrollIntoView = scrolled;
    Element.prototype.animate = lit;
    await open("/settings/director#disputed_finding");
    await waitFor(() => expect(kind("Disputed finding").contains(document.activeElement)).toBe(true));
    const target = row(kind("Disputed finding"));
    expect(scrolled.mock.contexts).toEqual([target]);
    expect(lit.mock.contexts).toEqual([target]);
  });
});

describe("a Director setting changed elsewhere", () => {
  it("marks the edited row, and the first press of Save sends nothing", async () => {
    let arrive: (director: DirectorSettings) => void = () => {};
    function Live() {
      const [director, setDirector] = useState(defaults);
      useEffect(() => {
        arrive = setDirector;
      }, []);
      return <SettingsDirector {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ director }) } })} />;
    }
    const { calls } = fakeDaemon({ "GET /api/director/learnings": () => json(200, { learnings: [] }), "GET /api/director/counts": noCounts });
    await renderApp(<Live />);
    fireEvent.change(answers(), { target: { value: "4" } });
    act(() => arrive({ ...defaults, answers_per_issue: 2, days_kept: 9 }));

    expect(row(answers()).textContent).toContain("This changed elsewhere, to 2, since you edited it.");
    expect(row(daysKept()).textContent).not.toContain("This changed elsewhere");
    await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: "Look again" })));
    expect(posted(calls)).toEqual([]);
    expect(within(bar()!).getByRole("button", { name: /^Save/ })).toBeDefined();
  });
});
