import { act, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { emptyState } from "./fleet";
import type { CouncilMembers, CouncilQuestion, CouncilVotes } from "./generated/rest";
import { SettingsCouncil } from "./SettingsCouncil";
import { settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp, type Reply } from "./test-utils";

vi.hoisted(() => {
  process.env.TZ = "Pacific/Auckland";
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const WIDTHS = [1100, 358];
const at = (width: number) => vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ width } as DOMRect);

const split = {
  at: "2027-01-01T22:04:05Z",
  question: "Should #7 run again?",
  votes: [
    { provider: "claude", model: "opus", choice: "Retry the run" },
    { provider: "codex", model: "gpt-5.4", choice: "Close the issue" },
    { provider: "grok", model: "grok-5" },
  ],
} satisfies CouncilVotes["votes"][number];
const unanimous = {
  at: "2026-07-31T11:30:00Z",
  question: "Is #12 still wanted?",
  votes: [
    { provider: "claude", model: "sonnet", choice: "Keep it" },
    { provider: "antigravity", model: "gemini-3-pro", choice: "Keep it" },
  ],
} satisfies CouncilVotes["votes"][number];
const newest = { question: "Is the page done?", choices: ["Yes", "No"], state: "done", votes: [], decided: 1 } satisfies CouncilQuestion;

const answers = (votes: CouncilVotes["votes"]): Record<string, Reply> => ({ "GET /api/council/votes": () => json(200, { votes } satisfies CouncilVotes) });

async function show(routes: Record<string, Reply>) {
  const daemon = fakeDaemon(routes);
  const state = { ...emptyState, synced: true, settings: settings({ council: { members: [{ model: "opus" }] } }) };
  await renderApp(<SettingsCouncil {...pageProps({ state, machines: [] })} />);
  await screen.findByRole("heading", { name: "Council" });
  return daemon;
}

const past = () => screen.findByRole("region", { name: "Past votes" });
const order = (...parts: HTMLElement[]) => parts.slice(1).every((part, i) => parts[i]!.compareDocumentPosition(part) & Node.DOCUMENT_POSITION_FOLLOWING);

describe("the past votes", () => {
  it.each(WIDTHS)("show when each question was asked, in the viewer's zone, and each member's choice, at %i pixels", async (width) => {
    at(width);
    await show(answers([split, unanimous]));
    const section = within(await past());
    expect(section.getByRole("heading", { name: "Past votes" })).toBeDefined();
    const entries = within(section.getByRole("list", { name: "Past votes" })).getAllByRole("article");
    expect(entries.map((entry) => entry.querySelector("time")?.textContent)).toEqual(["2 Jan 2027, 11:04", "31 Jul 2026, 23:30"]);
    expect(entries.map((entry) => within(entry).getByRole("heading").textContent)).toEqual([split.question, unanimous.question]);
    expect(entries.map((entry) => within(entry).getAllByRole("listitem").map((line) => [...line.children].map((part) => part.textContent)))).toEqual([
      [
        ["Claude · opus", "Retry the run"],
        ["Codex · gpt-5.4", "Close the issue"],
        ["Grok · grok-5", "The person"],
      ],
      [
        ["Claude · sonnet", "Keep it"],
        ["Antigravity · gemini-3-pro", "Keep it"],
      ],
    ]);
  });

  it.each(WIDTHS)("stand below the members and the newest decision and above the Council Review Gate, once, at %i pixels", async (width) => {
    at(width);
    await show({ ...answers([split]), "GET /api/council/members": () => json(200, { newest } satisfies CouncilMembers) });
    const decision = await screen.findByRole("region", { name: "Newest decision" });
    const section = await past();
    expect(order(screen.getByRole("list", { name: "Voting members" }), decision, section, screen.getByRole("region", { name: "Council Review Gate" }))).toBe(true);
    expect(screen.getAllByText("Past votes")).toHaveLength(1);
  });

  it("show nothing else and offer nothing to do", async () => {
    await show(answers([split]));
    const section = await past();
    expect(section.textContent).toBe("Past votes2 Jan 2027, 11:04Should #7 run again?Claude · opusRetry the runCodex · gpt-5.4Close the issueGrok · grok-5The person");
    expect(section.querySelectorAll("button, a, input, select, textarea")).toHaveLength(0);
  });

  it.each(WIDTHS)("are not on the page while there are none, and the page is as it was, at %i pixels", async (width) => {
    at(width);
    const unanswered: Record<string, Reply> = { "GET /api/council/votes": () => new Promise<Response>(() => {}) };
    const pages = [];
    for (const routes of [unanswered, answers([])]) {
      const daemon = await show(routes);
      await vi.waitFor(() => expect(daemon.reads.map(({ url }) => url)).toContain("/api/council/votes"));
      await screen.findByText("Ready for questions");
      expect(screen.queryByText("Past votes")).toBeNull();
      const gate = screen.getByRole("region", { name: "Council Review Gate" });
      expect(gate.previousElementSibling).toBe(screen.getByTestId("example-vote"));
      pages.push(gate.parentElement!.className + gate.className);
      document.body.replaceChildren();
    }
    expect(pages[0]).toBe(pages[1]);
  });

  it("are read again when the newest decision changes", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      let now: CouncilMembers = {};
      let votes: CouncilVotes["votes"] = [];
      await show({ "GET /api/council/members": () => json(200, now), "GET /api/council/votes": () => json(200, { votes }) });
      expect(screen.queryByText("Past votes")).toBeNull();
      now = { newest };
      votes = [split];
      await act(() => vi.advanceTimersByTimeAsync(31_000));
      await past();
    } finally {
      vi.useRealTimers();
    }
  });

  it("are read again when a split vote follows a decided question, which stays the newest decision", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      let now: CouncilMembers = { newest, voted: 2 };
      let votes: CouncilVotes["votes"] = [unanimous];
      await show({ "GET /api/council/members": () => json(200, now), "GET /api/council/votes": () => json(200, { votes }) });
      expect(within(await past()).queryByText(split.question)).toBeNull();
      await act(() => vi.advanceTimersByTimeAsync(1_000));
      now = { newest, voted: 5 };
      votes = [split, unanimous];
      await act(() => vi.advanceTimersByTimeAsync(31_000));
      expect(within(await past()).getByText(split.question)).toBeDefined();
    } finally {
      vi.useRealTimers();
    }
  });

  it.each(WIDTHS)("say so when they cannot be read, and show once they can, at %i pixels", async (width) => {
    at(width);
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      let reply = () => json(500, { error: "The store did not answer." });
      await show({ "GET /api/council/votes": () => reply() });
      await act(() => vi.advanceTimersByTimeAsync(10_000));
      expect(within(await past()).getByRole("alert").textContent).toBe("Foundry could not read the past votes.");
      reply = () => json(200, { votes: [split] });
      await act(() => vi.advanceTimersByTimeAsync(31_000));
      expect(within(await past()).getByText(split.question)).toBeDefined();
      expect(within(await past()).queryByRole("alert")).toBeNull();
      reply = () => json(500, { error: "The store did not answer." });
      await act(async () => {
        window.dispatchEvent(new Event("visibilitychange"));
        await vi.advanceTimersByTimeAsync(10_000);
      });
      expect(within(await past()).getByText(split.question)).toBeDefined();
      expect(within(await past()).queryByRole("alert")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("show a time that does not parse as it is stored", async () => {
    await show(answers([{ ...split, at: "not a time" }]));
    expect((await past()).querySelector("time")?.textContent).toBe("not a time");
  });

  it("keep saying they cannot be read while they are read again", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      let reply = (): Response | Promise<Response> => json(500, { error: "The store did not answer." });
      const daemon = await show({ "GET /api/council/votes": () => reply() });
      await act(() => vi.advanceTimersByTimeAsync(10_000));
      const alert = within(await past()).getByRole("alert");
      const reads = () => daemon.reads.filter(({ url }) => url === "/api/council/votes").length;
      const before = reads();
      reply = () => new Promise<Response>(() => {});
      await act(() => vi.advanceTimersByTimeAsync(31_000));
      expect(reads()).toBeGreaterThan(before);
      expect(screen.getByRole("alert")).toBe(alert);
    } finally {
      vi.useRealTimers();
    }
  });
});
