import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FactoryWaiting, Project } from "../api";
import type { IssueRef } from "../generated/wire";
import type { MachineView } from "../fleet";
import { ME } from "../test-fixtures";
import { withFleet } from "../test-utils";
import { TerminalActions } from "../TerminalMenu";
import type { FlowBoard, FlowCard } from "./place";
import { UpNext, upNextOrder } from "./UpNext";

const projects: Project[] = [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }];

const studio: MachineView = { id: ME, name: "foundry-studio", listed: true, status: "online", sample: null, workspaces: [] };

function entry(issue: number, extra: Partial<FactoryWaiting> = {}): FlowCard {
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

const after = (...numbers: number[]): { blocked_by: IssueRef[] } => ({ blocked_by: numbers.map((number) => ({ number })) });

const claimable = (count: number, from = 1) => Array.from({ length: count }, (_, at) => entry(from + at));

const boardOf = (next: FlowCard[]): FlowBoard => ({ columns: { need: [], next, building: [], gate: [], merge: [] }, offBoard: [] });

type Opts = { phone?: boolean; open?: boolean; onOpen?: () => void; selected?: string; onPick?: (card: FlowCard) => void; wrap?: (ui: ReactNode) => ReactNode };

function ui(cards: FlowCard[], opts: Opts = {}) {
  const queue = (
    <UpNext
      cards={cards}
      board={boardOf(cards)}
      projects={projects}
      machines={[studio]}
      phone={opts.phone ?? false}
      open={opts.open ?? false}
      onOpen={opts.onOpen ?? (() => {})}
      selected={opts.selected}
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
      const keys = (phone: boolean) => upNextOrder(cards, boardOf(cards), { phone, open: false, shown: { postponed: true, waiting: true } }).map((c) => c.key);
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
              const walked = upNextOrder(cards, boardOf(cards), { phone, open, shown: { postponed, waiting } }).map((card) => card.key);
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
      await waitFor(() => expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["New Claude session for #3", "New shell for #3"]));
      fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
      await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
      fireEvent.contextMenu(article("p1#1"));
      await waitFor(() => expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["New Claude session for #1", "New shell for #1"]));
    });
  });
});
