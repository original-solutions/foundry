import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ComponentProps, ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type FactoryStatus, type FactoryWaiting, type Project, setIssueLabels } from "../api";
import type { IssueKey, IssueRef } from "../generated/wire";
import { emptyState, type MachineView } from "../fleet";
import { ME, settings } from "../test-fixtures";
import { withBoard, withFleet } from "../test-utils";
import { TerminalActions } from "../TerminalMenu";
import { forgetExperiments, setExperiment } from "../experiments";
import { forgetLabels } from "./labels";
import type { FlowCard } from "./place";
import { useBoard } from "./useFlowBoard";
import { showGroup, UpNext, upNextOrder } from "./UpNext";

vi.mock("../api", async (importOriginal) => ({ ...(await importOriginal<typeof import("../api")>()), setIssueLabels: vi.fn() }));

const projects: Project[] = [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }];

const studio: MachineView = { id: ME, name: "foundry-studio", listed: true, status: "online", sample: null, workspaces: [] };

function entry(issue: IssueKey, extra: Partial<FactoryWaiting> = {}): FlowCard {
  const ready: FactoryWaiting = { issue, title: `issue ${issue}`, reason: "ready", run: null, ...extra };
  const blocked = (ready.blocked_by ?? []).length > 0;
  return {
    key: `p1#${issue}`,
    kind: "ready",
    column: "next",
    project: "p1",
    issue,
    issueUrl: `https://github.com/o/r/issues/${issue}`,
    title: ready.title,
    ready,
    blocked,
    workspaces: [],
    terminals: [],
    items: [],
    feedbackWaiting: false,
    dead: false,
    waitsForGateSlot: false,
  };
}

const after = (...numbers: IssueKey[]): { blocked_by: IssueRef[] } => ({ blocked_by: numbers.map((number) => ({ number })) });

const claimable = (count: number, from = 1) => Array.from({ length: count }, (_, at) => entry(from + at));

type Opts = { projects?: Project[]; phone?: boolean; open?: boolean; onOpen?: () => void; selected?: string; starts?: ComponentProps<typeof UpNext>["starts"]; onPick?: (card: FlowCard) => void; wrap?: (ui: ReactNode) => ReactNode };

function ui(cards: FlowCard[], opts: Opts = {}) {
  const queue = (
    <UpNext
      cards={cards}
      projects={opts.projects ?? projects}
      machines={[studio]}
      phone={opts.phone ?? false}
      open={opts.open ?? false}
      onOpen={opts.onOpen ?? (() => {})}
      selected={opts.selected}
      starts={opts.starts ?? new Map()}
      onPick={(card) => opts.onPick?.(card)}
    />
  );
  const client = new QueryClient({ defaultOptions: { mutations: { retry: false }, queries: { retry: false } } });
  return <QueryClientProvider client={client}>{opts.wrap ? opts.wrap(queue) : queue}</QueryClientProvider>;
}

const show = (cards: FlowCard[], opts: Opts = {}) => render(ui(cards, opts));

const article = (key: string) => document.querySelector(`article[data-card="${key}"]`) as HTMLElement;

const then = () => screen.getByRole("group", { name: "Then" });

const thenRows = () => within(then()).getAllByRole("article");

const placeOf = (row: HTMLElement) => row.textContent?.match(/^\d+/)?.[0];

afterEach(() => {
  cleanup();
  localStorage.clear();
  forgetLabels();
  forgetExperiments();
  vi.mocked(setIssueLabels).mockReset();
  vi.useRealTimers();
});

describe("Up next queue", () => {
  describe("the Next card", () => {
    it("heads the first claimable entry NEXT and shows its title in 14px", () => {
      show(claimable(3));
      const next = article("p1#1");
      expect(within(next).getByText("NEXT")).toBeDefined();
      const title = within(next).getByRole("heading", { name: "issue 1" });
      expect(title.className).toContain("text-sm");
      expect(title.className).toContain("font-semibold");
    });

    it("reads high priority on a priority:high entry and normal otherwise", () => {
      show([entry(1, { high_priority: true })]);
      expect(within(article("p1#1")).getByText("high priority")).toBeDefined();
      cleanup();
      show([entry(1)]);
      expect(within(article("p1#1")).getByText("normal")).toBeDefined();
    });

    it("is not a Then row", () => {
      show(claimable(3));
      expect(within(then()).queryByText("issue 1")).toBeNull();
    });
  });

  describe("what an allowed machine keeps waiting", () => {
    const said = "waiting for an allowed machine: mini: paused; studio: offline";
    const reasonOf = (key: string) => article(key).querySelector("[data-ready-reason]")?.textContent;

    it("is said on the Next card and on a Then row", () => {
      show([entry(1, { reason: said }), entry(2, { reason: said })]);
      expect(reasonOf("p1#1")).toBe(said);
      expect(reasonOf("p1#2")).toBe(said);
    });

    it("is not said of an entry that waits only for a run slot", () => {
      show([entry(1, { reason: "no run slot is free" }), entry(2, { reason: "no run slot is free" })]);
      expect(reasonOf("p1#1")).toBeUndefined();
      expect(reasonOf("p1#2")).toBeUndefined();
    });

    it("is not said under a group that already says why its entries wait", () => {
      showGroup("postponed", true);
      showGroup("waiting", true);
      show([entry(1), entry(2, { postponed: true, reason: "labelled postponed" }), entry(3, { ...after(1), reason: "waits on #1" })]);
      expect(reasonOf("p1#2")).toBeUndefined();
      expect(reasonOf("p1#3")).toBeUndefined();
    });
  });

  it("carries when an entry is likely to start, on the Next card and on its row, and nothing where there is no estimate", () => {
    const starts = new Map([1, 2].map((n) => [`p1#${n}`, n * 4]));
    show(claimable(3), { starts });
    expect(within(article("p1#1")).getByText("Likely to start in about 4m")).toBeDefined();
    expect(within(article("p1#2")).getByText("Likely to start in about 8m")).toBeDefined();
    expect(within(article("p1#3")).queryByText(/Likely to start/)).toBeNull();
  });

  describe("the Then list", () => {
    it("labels the list THEN and numbers its rows from 2", () => {
      show(claimable(4));
      expect(screen.getByText("THEN")).toBeDefined();
      expect(thenRows().map(placeOf)).toEqual(["2", "3", "4"]);
      expect(thenRows().map((row) => row.getAttribute("data-card"))).toEqual(["p1#2", "p1#3", "p1#4"]);
    });

    it("draws a row's title in 12px without a clamp", () => {
      show(claimable(2));
      const title = within(article("p1#2")).getByRole("heading", { name: "issue 2" });
      expect(title.className).toContain("text-xs");
      expect(title.className).not.toContain("line-clamp");
    });

    it("marks a priority:high row high and leaves the others bare", () => {
      show([entry(1), entry(2, { high_priority: true }), entry(3)]);
      expect(within(article("p1#2")).getByText("high")).toBeDefined();
      expect(within(article("p1#3")).queryByText("high")).toBeNull();
    });

    it("has no THEN label when only the Next card is claimable", () => {
      show(claimable(1));
      expect(screen.queryByText("THEN")).toBeNull();
      expect(screen.queryByRole("group", { name: "Then" })).toBeNull();
    });

    it("lists places 2 to 15 and a More row of the rest that are ready", () => {
      show(claimable(20));
      expect(thenRows().map(placeOf)).toEqual(Array.from({ length: 14 }, (_, at) => String(at + 2)));
      expect(screen.getByRole("button", { name: "5 more ready" })).toBeDefined();
    });

    it("draws no More row when the list fits", () => {
      show(claimable(15));
      expect(thenRows()).toHaveLength(14);
      expect(screen.queryByRole("button", { name: /more ready/ })).toBeNull();
    });

    it("asks to open from the More row and lists every claimable entry once open", () => {
      const onOpen = vi.fn();
      show(claimable(20), { onOpen });
      fireEvent.click(screen.getByRole("button", { name: "5 more ready" }));
      expect(onOpen).toHaveBeenCalledOnce();
      cleanup();
      show(claimable(20), { open: true });
      expect(thenRows().map(placeOf)).toEqual(Array.from({ length: 19 }, (_, at) => String(at + 2)));
      expect(screen.queryByRole("button", { name: /more ready/ })).toBeNull();
    });

    it("counts only claimable entries in the More row", () => {
      show([...claimable(18), entry(40, { postponed: true }), entry(41, after(1))]);
      expect(screen.getByRole("button", { name: "3 more ready" })).toBeDefined();
    });
  });

  describe("on a phone", () => {
    it("stops the Then list at place 5 before its More row", () => {
      show(claimable(12), { phone: true });
      expect(thenRows().map(placeOf)).toEqual(["2", "3", "4", "5"]);
      expect(screen.getByRole("button", { name: "7 more ready" })).toBeDefined();
    });

    it("draws no Waiting group", () => {
      show([entry(1), entry(2, after(1))], { phone: true });
      expect(screen.queryByRole("group", { name: "Waiting on another issue" })).toBeNull();
      expect(screen.queryByText("Waiting on another issue")).toBeNull();
    });

    it("still draws the Postponed group", () => {
      show([entry(1), entry(2, { postponed: true })], { phone: true });
      expect(screen.getByRole("group", { name: "Postponed" })).toBeDefined();
    });

    it("leaves waiting entries out of the J and K order even when the Waiting group is shown", () => {
      const cards = [entry(1), entry(2, { postponed: true }), entry(3, after(1))];
      const keys = (phone: boolean) => upNextOrder(cards, { phone, open: false, shown: { postponed: true, waiting: true } }).map((c) => c.key);
      expect(keys(true)).toEqual(["p1#1", "p1#2"]);
      expect(keys(false)).toEqual(["p1#1", "p1#2", "p1#3"]);
    });
  });

  describe("the J and K order", () => {
    it("walks exactly the entries drawn, in the order drawn, on every width, cut and group choice", () => {
      const cards = [...claimable(18), entry(40, { postponed: true }), entry(41, after(30)), entry(42, { postponed: true, ...after(1) }), entry(43, after(1)), entry(44, after(30))];
      for (const phone of [false, true]) {
        for (const open of [false, true]) {
          for (const postponed of [false, true]) {
            for (const waiting of [false, true]) {
              localStorage.setItem("flow.upnext.postponed", postponed ? "shown" : "hidden");
              localStorage.setItem("flow.upnext.waiting", waiting ? "shown" : "hidden");
              show(cards, { phone, open });
              const drawn = Array.from(document.querySelectorAll("article[data-card]")).map((node) => node.getAttribute("data-card"));
              const walked = upNextOrder(cards, { phone, open, shown: { postponed, waiting } }).map((card) => card.key);
              expect({ phone, open, postponed, waiting, walked }).toEqual({ phone, open, postponed, waiting, walked: drawn });
              cleanup();
            }
          }
        }
      }
    });
  });

  describe("the unlocks badge", () => {
    it("counts the queued entries that name a claimable entry and gives none to an entry nothing names", () => {
      show([entry(1), entry(4), entry(2, after(1)), entry(3, after(1))]);
      expect(within(article("p1#1")).getByText("unlocks 2")).toBeDefined();
      expect(within(article("p1#4")).queryByText(/unlocks/)).toBeNull();
    });

    it("sits on a Then row as well as the Next card", () => {
      show([entry(1), entry(4), entry(2, after(4)), entry(3, after(4)), entry(5, after(4))]);
      expect(within(article("p1#4")).getByText("unlocks 3")).toBeDefined();
      expect(within(article("p1#1")).queryByText(/unlocks/)).toBeNull();
    });

    it("draws its words and count as one run of text, as the frame does", () => {
      show([entry(1), entry(2, after(1)), entry(3, after(1))]);
      const badge = within(article("p1#1")).getByText("unlocks 2");
      expect(Array.from(badge.childNodes).map((node) => node.textContent)).toEqual(["unlocks 2"]);
    });
  });

  describe("the Postponed group", () => {
    const cards = () => [entry(1), entry(2), entry(5, { postponed: true }), entry(6, { postponed: true })];

    it("reads Postponed, its count, Show and why the factory skips them", () => {
      show(cards());
      const group = screen.getByRole("group", { name: "Postponed" });
      expect(within(group).getByText("Postponed")).toBeDefined();
      expect(within(group).getByText("2")).toBeDefined();
      expect(within(group).getByRole("button", { name: "Show" })).toBeDefined();
      expect(within(group).getByText("Labelled postponed, so the factory skips them")).toBeDefined();
    });

    it("starts hidden", () => {
      show(cards());
      expect(article("p1#5")).toBeNull();
      expect(article("p1#6")).toBeNull();
    });

    it("lists its entries as rows without a place once shown and then reads Hide", () => {
      show(cards());
      fireEvent.click(screen.getByRole("button", { name: "Show" }));
      const listed = screen.getByRole("group", { name: "Postponed entries" });
      expect(within(listed).getAllByRole("article").map((row) => row.getAttribute("data-card"))).toEqual(["p1#5", "p1#6"]);
      expect(within(listed).getAllByRole("article").map(placeOf)).toEqual([undefined, undefined]);
      const group = screen.getByRole("group", { name: "Postponed" });
      expect(within(group).getByRole("button", { name: "Hide" })).toBeDefined();
      fireEvent.click(within(group).getByRole("button", { name: "Hide" }));
      expect(article("p1#5")).toBeNull();
    });

    it("is not drawn when no entry is postponed", () => {
      show(claimable(3));
      expect(screen.queryByRole("group", { name: "Postponed" })).toBeNull();
    });

    it("keeps the choice across a remount", () => {
      show(cards());
      fireEvent.click(screen.getByRole("button", { name: "Show" }));
      expect(localStorage.getItem("flow.upnext.postponed")).toBe("shown");
      cleanup();
      show(cards());
      expect(article("p1#5")).not.toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Hide" }));
      cleanup();
      show(cards());
      expect(article("p1#5")).toBeNull();
    });
  });

  describe("storage that throws", () => {
    const cards = () => [entry(1), entry(5, { postponed: true }), entry(3, after(1))];

    it("still draws both groups hidden and lets Show and Hide work for this page", () => {
      const read = vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
        throw new Error("denied");
      });
      const write = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
        throw new Error("denied");
      });
      show(cards());
      const postponed = screen.getByRole("group", { name: "Postponed" });
      expect(screen.getByRole("group", { name: "Waiting on another issue" })).toBeDefined();
      expect(article("p1#5")).toBeNull();
      fireEvent.click(within(postponed).getByRole("button", { name: "Show" }));
      expect(article("p1#5")).not.toBeNull();
      fireEvent.click(within(postponed).getByRole("button", { name: "Hide" }));
      expect(article("p1#5")).toBeNull();
      read.mockRestore();
      write.mockRestore();
      fireEvent.click(within(postponed).getByRole("button", { name: "Show" }));
      fireEvent.click(within(postponed).getByRole("button", { name: "Hide" }));
    });
  });

  describe("the Waiting group", () => {
    const cards = () => [entry(1), entry(2), entry(3, after(1)), entry(4, after(1)), entry(7, after(2)), entry(8, { blocked_by: [{ repo: "a/b", number: 9 }] })];

    it("reads Waiting on another issue, its count, Show and the blocker that holds back most", () => {
      show(cards());
      const group = screen.getByRole("group", { name: "Waiting on another issue" });
      expect(within(group).getByText("Waiting on another issue")).toBeDefined();
      expect(within(group).getByText("4")).toBeDefined();
      expect(within(group).getByRole("button", { name: "Show" })).toBeDefined();
      expect(within(group).getByText("#1 holds back 2")).toBeDefined();
    });

    it("starts hidden", () => {
      show(cards());
      expect(article("p1#3")).toBeNull();
    });

    it("lists its entries grouped by first blocker once shown and then reads Hide", () => {
      show(cards());
      fireEvent.click(screen.getByRole("button", { name: "Show" }));
      const keys = (name: string) => within(screen.getByRole("group", { name })).getAllByRole("article").map((row) => row.getAttribute("data-card"));
      expect(keys("After #1")).toEqual(["p1#3", "p1#4"]);
      expect(keys("After #2")).toEqual(["p1#7"]);
      expect(keys("After a/b#9")).toEqual(["p1#8"]);
      const group = screen.getByRole("group", { name: "Waiting on another issue" });
      fireEvent.click(within(group).getByRole("button", { name: "Hide" }));
      expect(article("p1#3")).toBeNull();
    });

    it("is not drawn when nothing waits", () => {
      show(claimable(3));
      expect(screen.queryByRole("group", { name: "Waiting on another issue" })).toBeNull();
    });

    it("keeps the choice across a remount apart from the Postponed one", () => {
      const both = () => [...cards(), entry(20, { postponed: true })];
      show(both());
      fireEvent.click(within(screen.getByRole("group", { name: "Waiting on another issue" })).getByRole("button", { name: "Show" }));
      expect(localStorage.getItem("flow.upnext.waiting")).toBe("shown");
      cleanup();
      show(both());
      expect(article("p1#3")).not.toBeNull();
      expect(article("p1#20")).toBeNull();
      expect(localStorage.getItem("flow.upnext.postponed")).toBeNull();
    });
  });

  describe("each entry", () => {
    it("is an article that picks its card", () => {
      const onPick = vi.fn();
      show([entry(1), entry(2), entry(3, { postponed: true })], { onPick });
      fireEvent.click(within(article("p1#1")).getByText("issue 1"));
      fireEvent.click(within(article("p1#2")).getByText("issue 2"));
      fireEvent.click(screen.getByRole("button", { name: "Show" }));
      fireEvent.click(within(article("p1#3")).getByText("issue 3"));
      expect(onPick.mock.calls.map(([card]) => (card as FlowCard).key)).toEqual(["p1#1", "p1#2", "p1#3"]);
    });

    it("marks the selected entry current", () => {
      show(claimable(3), { selected: "p1#2" });
      expect(article("p1#2").getAttribute("aria-current")).toBe("true");
      expect(article("p1#1").getAttribute("aria-current")).toBeNull();
    });

    it("opens the card menu on right-click", async () => {
      const wrap = (inner: ReactNode) =>
        withFleet(
          <TerminalActions onOpen={() => {}} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}} onNewTask={() => {}}>
            {inner}
          </TerminalActions>,
          { machines: [studio] },
        );
      show(claimable(3), { wrap });
      fireEvent.contextMenu(article("p1#3"));
      await waitFor(() => expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["New Claude session for #3", "New shell for #3", "Postpone", "Select…"]));
      fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
      await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
      fireEvent.contextMenu(article("p1#1"));
      await waitFor(() => expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["New Claude session for #1", "New shell for #1", "Postpone", "Select…"]));
    });
  });

  describe("label changes", () => {
    const labels = vi.mocked(setIssueLabels);

    function statusOf(ready: FactoryWaiting[]): FactoryStatus {
      return { project: "p1", pass: 1, holds: true, generation: 1, not_holding: null, idle: null, owner_ignored: false, ready, feedback_waiting: [], runs: [], held_up: [], gate_infra: [], finished: [], foreign: [], credential: null };
    }

    const issue = (number: number, extra: Partial<FactoryWaiting> = {}): FactoryWaiting => ({ issue: number, title: `issue ${number}`, reason: "ready", run: null, ...extra });

    function Queue() {
      const board = useBoard();
      return <UpNext cards={board.columns.next} projects={projects} machines={[studio]} phone={false} open={false} onOpen={() => {}} selected={undefined} starts={new Map()} onPick={() => {}} />;
    }

    function tree(ready: FactoryWaiting[]) {
      const state = { ...emptyState, synced: true, settings: settings({ projects }), factory: { p1: statusOf(ready) } };
      return withFleet(withBoard(<Queue />), { state, sent: state, machines: [studio] });
    }

    const client = () => new QueryClient({ defaultOptions: { queries: { retry: false, enabled: false } } });

    function live(ready: FactoryWaiting[]) {
      const queries = client();
      const view = render(<QueryClientProvider client={queries}>{tree(ready)}</QueryClientProvider>);
      return { status: (next: FactoryWaiting[]) => view.rerender(<QueryClientProvider client={queries}>{tree(next)}</QueryClientProvider>) };
    }

    const nextKey = () => document.querySelector("article[data-card] [data-meta]")?.closest("article")?.getAttribute("data-card");

    const thenKeys = () => (screen.queryByRole("group", { name: "Then" }) ? within(then()).getAllByRole("article").map((row) => row.getAttribute("data-card")) : []);

    const items = () => Array.from(screen.getByRole("menu").querySelectorAll("[role^=menuitem]")).map((item) => `${item.textContent}${item.getAttribute("aria-checked") === "true" ? " ✓" : ""}`);

    async function choose(key: string, label: string) {
      fireEvent.contextMenu(article(key));
      const item = await screen.findByText(label, { selector: "[role^=menuitem] span" });
      fireEvent.click(item);
      await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    }

    function answer() {
      let settle: { ok: () => void; no: (reason: string) => void } = { ok: () => {}, no: () => {} };
      labels.mockImplementationOnce(() => new Promise<void>((resolve, reject) => (settle = { ok: resolve, no: (reason) => reject(new Error(reason)) })));
      return () => settle;
    }

    it("adds the priority group after the New items, the current priority checked", async () => {
      const wrap = (inner: ReactNode) =>
        withFleet(
          <TerminalActions onOpen={() => {}} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}} onNewTask={() => {}}>
            {inner}
          </TerminalActions>,
          { machines: [studio] },
        );
      show([entry(1, { high_priority: true }), entry(2)], { wrap });
      fireEvent.contextMenu(article("p1#1"));
      await waitFor(() => expect(items()).toEqual(["New Claude session for #1", "New shell for #1", "High priority ✓", "Normal priority", "Postpone", "Select…"]));
      expect(screen.getByRole("menuitemradio", { name: "High priority" }).getAttribute("aria-checked")).toBe("true");
      fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
      await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
      fireEvent.contextMenu(article("p1#2"));
      await waitFor(() => expect(items()).toEqual(["New Claude session for #2", "New shell for #2", "High priority", "Normal priority ✓", "Postpone", "Select…"]));
    });

    it("offers Release in place of Postpone on a postponed row", async () => {
      showGroup("postponed", true);
      show([entry(1), entry(2, { postponed: true })]);
      fireEvent.contextMenu(article("p1#2"));
      await waitFor(() => expect(items()).toEqual(["High priority", "Normal priority ✓", "Release", "Select…"]));
    });

    it("raises a Then row to the Next card at once and keeps it there until a status shows the change", async () => {
      const done = answer();
      const view = live([issue(1), issue(2), issue(3)]);
      expect(thenKeys()).toEqual(["p1#2", "p1#3"]);
      await choose("p1#3", "High priority");
      expect(labels).toHaveBeenCalledWith("p1", 3, { priority: "high" });
      expect(nextKey()).toBe("p1#3");
      expect(thenKeys()).toEqual(["p1#1", "p1#2"]);
      await act(async () => done().ok());
      view.status([issue(1), issue(2), issue(3)]);
      expect(nextKey()).toBe("p1#3");
      view.status([issue(3, { high_priority: true }), issue(1), issue(2)]);
      expect(nextKey()).toBe("p1#3");
      view.status([issue(1), issue(2), issue(3)]);
      expect(nextKey()).toBe("p1#1");
    });

    it("lets the moved entry go back after 60 s when no status shows the change", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      labels.mockResolvedValue(undefined);
      live([issue(1), issue(2), issue(3)]);
      await choose("p1#2", "High priority");
      expect(nextKey()).toBe("p1#2");
      act(() => vi.advanceTimersByTime(59_000));
      expect(nextKey()).toBe("p1#2");
      act(() => vi.advanceTimersByTime(1_000));
      expect(nextKey()).toBe("p1#1");
    });

    it("lowers a high Next card below the earlier normal entries", async () => {
      labels.mockResolvedValue(undefined);
      live([issue(5, { high_priority: true }), issue(2), issue(3)]);
      expect(nextKey()).toBe("p1#5");
      await choose("p1#5", "Normal priority");
      expect(labels).toHaveBeenCalledWith("p1", 5, { priority: "normal" });
      expect(nextKey()).toBe("p1#2");
      expect(thenKeys()).toEqual(["p1#3", "p1#5"]);
    });

    it("sends nothing for the priority already checked", async () => {
      live([issue(1), issue(2)]);
      await choose("p1#2", "Normal priority");
      expect(labels).not.toHaveBeenCalled();
    });

    it("postpones an entry into the Postponed group and releases it back", async () => {
      labels.mockResolvedValue(undefined);
      showGroup("postponed", true);
      live([issue(1), issue(2), issue(3)]);
      await choose("p1#2", "Postpone");
      expect(labels).toHaveBeenCalledWith("p1", 2, { postponed: true });
      expect(thenKeys()).toEqual(["p1#3"]);
      const postponed = screen.getByRole("group", { name: "Postponed entries" });
      expect(within(postponed).getAllByRole("article").map((row) => row.getAttribute("data-card"))).toEqual(["p1#2"]);
      await choose("p1#2", "Release");
      expect(labels).toHaveBeenLastCalledWith("p1", 2, { postponed: false });
      expect(thenKeys()).toEqual(["p1#2", "p1#3"]);
      expect(screen.queryByRole("group", { name: "Postponed" })).toBeNull();
    });

    it("moves a refused change back and shows the daemon's reason until the next label change", async () => {
      const refused = answer();
      live([issue(1), issue(2), issue(3)]);
      await choose("p1#3", "High priority");
      expect(nextKey()).toBe("p1#3");
      expect(screen.queryByRole("alert")).toBeNull();
      await act(async () => refused().no("only the lease holder may label issues"));
      expect(nextKey()).toBe("p1#1");
      expect(thenKeys()).toEqual(["p1#2", "p1#3"]);
      const alert = screen.getByRole("alert");
      expect(alert.textContent).toBe("only the lease holder may label issues");
      expect(alert.className).toContain("text-(--flow-err)");
      answer();
      await choose("p1#2", "Postpone");
      expect(screen.queryByRole("alert")).toBeNull();
    });

    it("offers the group on a shown Waiting row and postpones it into the Postponed group", async () => {
      labels.mockResolvedValue(undefined);
      showGroup("waiting", true);
      showGroup("postponed", true);
      live([issue(1), issue(2), issue(3, { blocked_by: [{ number: 1 }] })]);
      const waiting = screen.getByRole("group", { name: "After #1" });
      expect(within(waiting).getAllByRole("article").map((row) => row.getAttribute("data-card"))).toEqual(["p1#3"]);
      fireEvent.contextMenu(article("p1#3"));
      await waitFor(() => expect(items()).toEqual(["High priority", "Normal priority ✓", "Postpone", "Select…"]));
      fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
      await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
      await choose("p1#3", "Postpone");
      expect(labels).toHaveBeenCalledWith("p1", 3, { postponed: true });
      const postponed = screen.getByRole("group", { name: "Postponed entries" });
      expect(within(postponed).getAllByRole("article").map((row) => row.getAttribute("data-card"))).toEqual(["p1#3"]);
      expect(screen.queryByRole("group", { name: "After #1" })).toBeNull();
    });

    describe("the Next card's meta", () => {
      it("looks as it did at rest and opens the same group on a click", async () => {
        labels.mockResolvedValue(undefined);
        live([issue(1), issue(2)]);
        const meta = within(article("p1#1")).getByRole("button", { name: "normal" });
        expect(meta.closest("[data-meta]")?.textContent).toBe("normal");
        expect(screen.queryByRole("menu")).toBeNull();
        fireEvent.keyDown(meta, { key: "Enter" });
        await waitFor(() => expect(items()).toEqual(["High priority", "Normal priority ✓", "Postpone", "Select…"]));
        fireEvent.click(screen.getByRole("menuitemradio", { name: "High priority" }));
        expect(labels).toHaveBeenCalledWith("p1", 1, { priority: "high" });
        await waitFor(() => expect(within(article("p1#1")).getByRole("button", { name: "high priority" })).toBeDefined());
      });
    });

    describe("select mode", () => {
      const box = (key: string) => within(article(key)).getByRole("checkbox", { name: `Select issue ${key.split("#")[1]}` });

      it("shows nothing of select mode until Select… is chosen", async () => {
        live([issue(1), issue(2), issue(3)]);
        expect(screen.queryAllByRole("checkbox")).toEqual([]);
        expect(screen.queryByText(/selected$/)).toBeNull();
        await choose("p1#2", "Select…");
        expect(screen.getAllByRole("checkbox").map((check) => check.getAttribute("aria-label"))).toEqual(["Select issue 1", "Select issue 2", "Select issue 3"]);
        expect(screen.getByText("1 selected")).toBeDefined();
        expect(["High", "Normal", "Postpone", "Release", "Done"].map((name) => screen.getByRole("button", { name }).textContent)).toEqual(["High", "Normal", "Postpone", "Release", "Done"]);
        expect((box("p1#2") as HTMLInputElement).checked).toBe(true);
        fireEvent.click(box("p1#3"));
        expect(screen.getByText("2 selected")).toBeDefined();
      });

      it("sends a change only to the selected entries it applies to and leaves once all are answered", async () => {
        const first = answer();
        const second = answer();
        live([issue(1, { high_priority: true }), issue(2), issue(3), issue(4)]);
        await choose("p1#1", "Select…");
        fireEvent.click(box("p1#2"));
        fireEvent.click(box("p1#3"));
        fireEvent.click(screen.getByRole("button", { name: "High" }));
        expect(labels.mock.calls).toEqual([
          ["p1", 2, { priority: "high" }],
          ["p1", 3, { priority: "high" }],
        ]);
        expect(screen.getAllByRole("checkbox")).toHaveLength(4);
        await act(async () => first().ok());
        expect(screen.getAllByRole("checkbox")).toHaveLength(4);
        await act(async () => second().ok());
        await waitFor(() => expect(screen.queryAllByRole("checkbox")).toEqual([]));
        expect(screen.queryByText(/selected$/)).toBeNull();
        expect(screen.queryByRole("alert")).toBeNull();
      });

      it("releases only the postponed entries it holds", async () => {
        labels.mockResolvedValue(undefined);
        showGroup("postponed", true);
        live([issue(1), issue(2, { postponed: true })]);
        await choose("p1#2", "Select…");
        fireEvent.click(box("p1#1"));
        fireEvent.click(screen.getByRole("button", { name: "Release" }));
        expect(labels.mock.calls).toEqual([["p1", 2, { postponed: false }]]);
        await waitFor(() => expect(screen.queryAllByRole("checkbox")).toEqual([]));
      });

      it("sums up the refusals in the alert line", async () => {
        labels.mockRejectedValueOnce(new Error("first reason")).mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("second reason"));
        live([issue(1), issue(2), issue(3)]);
        await choose("p1#1", "Select…");
        fireEvent.click(box("p1#2"));
        fireEvent.click(box("p1#3"));
        fireEvent.click(screen.getByRole("button", { name: "Postpone" }));
        expect(labels).toHaveBeenCalledTimes(3);
        expect((await screen.findByRole("alert")).textContent).toBe("2 of 3 were refused: first reason");
        expect(screen.queryAllByRole("checkbox")).toEqual([]);
        expect(nextKey()).toBe("p1#1");
        expect(thenKeys()).toEqual(["p1#3"]);
      });

      it("sends a bulk change to a ticked Waiting row", async () => {
        labels.mockResolvedValue(undefined);
        showGroup("waiting", true);
        live([issue(1), issue(2), issue(3, { blocked_by: [{ number: 1 }] })]);
        await choose("p1#2", "Select…");
        fireEvent.click(box("p1#3"));
        expect(screen.getByText("2 selected")).toBeDefined();
        fireEvent.click(screen.getByRole("button", { name: "High" }));
        expect(labels.mock.calls).toEqual([
          ["p1", 2, { priority: "high" }],
          ["p1", 3, { priority: "high" }],
        ]);
        await waitFor(() => expect(screen.queryAllByRole("checkbox")).toEqual([]));
      });

      it("leaves and says so when a request gets no answer in 20 s", async () => {
        vi.useFakeTimers({ shouldAdvanceTime: true });
        labels.mockImplementationOnce(() => new Promise<void>(() => {})).mockResolvedValueOnce(undefined);
        live([issue(1), issue(2), issue(3)]);
        await choose("p1#1", "Select…");
        fireEvent.click(box("p1#2"));
        fireEvent.click(screen.getByRole("button", { name: "Postpone" }));
        expect(labels).toHaveBeenCalledTimes(2);
        await act(async () => {});
        expect((screen.getByRole("button", { name: "High" }) as HTMLButtonElement).disabled).toBe(true);
        await act(async () => vi.advanceTimersByTime(20_000));
        expect(screen.queryAllByRole("checkbox")).toEqual([]);
        expect(screen.getByRole("alert").textContent).toBe("1 of 2 were refused: No answer in 20 s; the label may still change");
        expect(nextKey()).toBe("p1#1");
      });

      it("keeps the selection when Esc closes a card menu", async () => {
        live([issue(1), issue(2), issue(3)]);
        await choose("p1#1", "Select…");
        fireEvent.click(box("p1#2"));
        fireEvent.contextMenu(article("p1#3"));
        await screen.findByRole("menu");
        fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
        await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
        expect(screen.getAllByRole("checkbox")).toHaveLength(3);
        expect(screen.getByText("2 selected")).toBeDefined();
      });

      it("ticks in the board's accent colour", async () => {
        live([issue(1), issue(2)]);
        await choose("p1#1", "Select…");
        expect(box("p1#1").className).toContain("accent-(--flow-accent)");
      });

      it("leaves without sending on Esc and on Done", async () => {
        live([issue(1), issue(2), issue(3)]);
        await choose("p1#1", "Select…");
        fireEvent.click(box("p1#2"));
        fireEvent.keyDown(window, { key: "Escape" });
        expect(screen.queryAllByRole("checkbox")).toEqual([]);
        await choose("p1#1", "Select…");
        fireEvent.click(screen.getByRole("button", { name: "Done" }));
        expect(screen.queryAllByRole("checkbox")).toEqual([]);
        expect(labels).not.toHaveBeenCalled();
      });
    });
  });
});

describe("the names of what an entry unlocks", () => {
  const on = () => setExperiment("unlocks", true);
  const names = (key: string) => within(article(key)).queryByRole("list", { name: /^Unlocked by/ });
  const lines = (key: string) => within(names(key)!).getAllByRole("listitem").map((line) => line.textContent);
  const queued = () => [entry(1), entry(4), entry(2, after(1, 9)), entry(3, after(1)), entry(5, after(4))];

  it("shows none while the experiment is off", () => {
    show(queued());
    expect(names("p1#1")).toBeNull();
    expect(names("p1#4")).toBeNull();
    expect(document.querySelector("[data-unlocked]")).toBeNull();
  });

  it("lists number and title under the NEXT card and a THEN row, those that wait on nothing else first", () => {
    on();
    show(queued());
    expect(lines("p1#1")).toEqual(["#3issue 3", "#2issue 2still after #9"]);
    expect(lines("p1#4")).toEqual(["#5issue 5"]);
    expect(within(article("p1#1")).getByText("unlocks 2")).toBeDefined();
    expect(within(article("p1#4")).getByText("unlocks 1")).toBeDefined();
    for (const key of ["p1#1", "p1#4"]) expect(within(article(key)).getByRole("heading").nextElementSibling?.contains(names(key))).toBe(true);
  });

  it("lists nothing under an entry that unlocks nothing", () => {
    on();
    show([entry(1), entry(2)]);
    expect(names("p1#1")).toBeNull();
    expect(names("p1#2")).toBeNull();
    expect(screen.queryByText(/^unlocks/)).toBeNull();
  });

  it("leaves a postponed issue out of the list and the badge, and only while on", () => {
    const cards = [entry(1), entry(4), entry(2, after(1)), entry(3, { ...after(1), postponed: true }), entry(5, { ...after(4), postponed: true })];
    show(cards);
    expect(within(article("p1#1")).getByText("unlocks 2")).toBeDefined();
    expect(within(article("p1#4")).getByText("unlocks 1")).toBeDefined();
    act(on);
    expect(lines("p1#1")).toEqual(["#2issue 2"]);
    expect(within(article("p1#1")).getByText("unlocks 1")).toBeDefined();
    expect(names("p1#4")).toBeNull();
    expect(within(article("p1#4")).queryByText(/^unlocks/)).toBeNull();
  });

  it("neither lists nor counts another project's issue", () => {
    const both = [...projects, { id: "p2", name: "other", repo: "https://github.com/o/other" }];
    const crossing: FlowCard = {
      ...entry(7, { blocked_by: [{ repo: "o/r", number: 1 }] }),
      key: "p2#7",
      project: "p2",
      issueUrl: "https://github.com/o/other/issues/7",
    };
    on();
    show([entry(1), entry(4), entry(5, after(4)), crossing], { projects: both });
    expect(names("p1#1")).toBeNull();
    expect(within(article("p1#1")).queryByText(/^unlocks/)).toBeNull();
    expect(lines("p1#4")).toEqual(["#5issue 5"]);
  });

  it("shows five lines, then the rest in place", () => {
    on();
    const onPick = vi.fn();
    show([entry(1), ...claimable(7, 10).map((card) => entry(card.issue as number, after(1)))], { onPick });
    expect(lines("p1#1")).toHaveLength(5);
    expect(within(article("p1#1")).getByText("unlocks 7")).toBeDefined();
    fireEvent.click(within(article("p1#1")).getByRole("button", { name: "2 more" }));
    expect(lines("p1#1")).toHaveLength(7);
    expect(within(article("p1#1")).queryByRole("button", { name: /more$/ })).toBeNull();
    expect(document.activeElement).toBe(within(article("p1#1")).getByRole("link", { name: "#15" }));
    expect(onPick).not.toHaveBeenCalled();
  });

  it("shows exactly five with no button", () => {
    on();
    show([entry(1), ...claimable(5, 10).map((card) => entry(card.issue as number, after(1)))]);
    expect(lines("p1#1")).toHaveLength(5);
    expect(within(article("p1#1")).queryByRole("button", { name: /more$/ })).toBeNull();
  });

  it("links the number to the issue in a new tab, and a press on a line picks nothing", () => {
    on();
    const onPick = vi.fn();
    show(queued(), { onPick });
    const link = within(names("p1#1")!).getByRole("link", { name: "#3" });
    expect(link.getAttribute("href")).toBe("https://github.com/o/r/issues/3");
    expect(link.getAttribute("target")).toBe("_blank");
    fireEvent.click(within(names("p1#1")!).getByText("issue 3"));
    fireEvent.click(link);
    fireEvent.click(names("p1#1")!);
    expect(onPick).not.toHaveBeenCalled();
    fireEvent.click(within(article("p1#1")).getByRole("heading"));
    expect(onPick).toHaveBeenCalledTimes(1);
  });

  it("names an issue with a prefixed key by that key, with no link, and still moves the focus to the first line it adds", () => {
    on();
    const unlinked = (issue: IssueKey, extra?: Partial<FactoryWaiting>): FlowCard => ({ ...entry(issue, extra), issueUrl: undefined });
    show([unlinked("ISS-1"), ...["ISS-2", "ISS-3", "ISS-4", "ISS-5", "ISS-6", "ISS-7"].map((key) => unlinked(key, after("ISS-1")))]);
    expect(names("p1#ISS-1")?.getAttribute("aria-label")).toBe("Unlocked by ISS-1");
    expect(lines("p1#ISS-1")[0]).toBe("ISS-2issue ISS-2");
    expect(names("p1#ISS-1")?.querySelector("a")).toBeNull();
    fireEvent.click(within(article("p1#ISS-1")).getByRole("button", { name: "1 more" }));
    expect(document.activeElement?.textContent).toBe("ISS-7");
  });

  it("changes neither the order, the THEN rows nor the groups", () => {
    showGroup("postponed", true);
    showGroup("waiting", true);
    const cards = [...claimable(20), entry(30, after(1)), entry(31, after(2)), entry(32, { ...after(1), postponed: true })];
    const drawn = () => [...document.querySelectorAll("article")].map((one) => one.dataset.card);
    show(cards);
    const was = drawn();
    const rows = thenRows().length;
    act(on);
    expect(drawn()).toEqual(was);
    expect(thenRows()).toHaveLength(rows);
    expect(names("p1#30")).toBeNull();
    expect(names("p1#32")).toBeNull();
  });

  it("keeps the badge a waiting entry has, and names nothing under it", () => {
    showGroup("waiting", true);
    on();
    show([entry(1), entry(2, after(1)), entry(3, after(2))]);
    expect(within(article("p1#2")).getByText("unlocks 1")).toBeDefined();
    expect(names("p1#2")).toBeNull();
  });
});
