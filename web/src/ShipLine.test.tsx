import { act, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { PullRequest, Shipping } from "./api";
import { fleet, locate, type FactoryRun, type Located } from "./fleet";
import type { Glyph } from "./labels";
import { ShipChip, ShipLine, shipLine } from "./ShipLine";
import { CHECKS_EVERY, checksPending } from "./shippingRead";
import { ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { json, renderApp } from "./test-utils";

function answer(...answers: Shipping[]): string[] {
  const urls: string[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      urls.push(url);
      const next = answers.shift();
      if (!next) throw new Error("unexpected request");
      return json(200, next);
    }),
  );
  return urls;
}

const at = (over: Partial<Shipping> = {}): Shipping => ({ branch: "fix-login", pushed: false, unpushed: 0, pr: null, unreachable: false, ...over });
const pr = (over: Partial<PullRequest> = {}): PullRequest => ({
  number: 12,
  title: "Fix the login form",
  url: "https://github.com/o/r/pull/12",
  state: "open",
  draft: false,
  checks: "none",
  review: "none",
  ...over,
});
const words = (s: Shipping) => {
  const line = shipLine(s);
  return line && [line.lead, ...line.notes.map((n) => n.text)].join(" · ");
};

afterEach(() => vi.unstubAllGlobals());

describe("shipLine", () => {
  it("says nothing of a branch that was never pushed and has nothing to push", () => {
    expect(shipLine(at())).toBeUndefined();
  });

  it("says what is only on this machine before the branch reaches GitHub", () => {
    expect(words(at({ unpushed: 1 }))).toBe("Not pushed · 1 commit only here");
    expect(words(at({ unpushed: 3 }))).toBe("Not pushed · 3 commits only here");
  });

  it("says a pushed branch has no pull request, or that GitHub could not be asked", () => {
    expect(words(at({ pushed: true }))).toBe("Pushed · No PR yet");
    expect(words(at({ pushed: true, unpushed: 2 }))).toBe("Pushed · No PR yet · 2 commits not pushed");
    expect(words(at({ pushed: true, unreachable: true }))).toBe("Pushed · GitHub not reachable");
  });

  it("names an open pull request by its checks and review, worst first", () => {
    expect(words(at({ pushed: true, pr: pr({ checks: "failing", review: "required" }) }))).toBe("PR #12 · Checks failing · Review required");
    expect(words(at({ pushed: true, pr: pr({ checks: "pending", review: "changes_requested" }) }))).toBe("PR #12 · Checks running · Changes requested");
    expect(words(at({ pushed: true, pr: pr({ checks: "passing", review: "approved" }) }))).toBe("PR #12 · Checks pass · Approved");
    expect(words(at({ pushed: true, pr: pr({ draft: true }) }))).toBe("Draft PR #12");
    expect(words(at({ pushed: true, unpushed: 1, pr: pr() }))).toBe("PR #12 · 1 commit not pushed");
    expect(shipLine(at({ pushed: true, pr: pr({ checks: "failing" }) }))?.tone).toBe("bad");
    expect(shipLine(at({ pushed: true, pr: pr({ checks: "passing", review: "approved" }) }))?.tone).toBe("good");
  });

  it("says a pull request merged or closed, and any work that came after it", () => {
    expect(shipLine(at({ pushed: true, pr: pr({ state: "merged" }) }))?.lead).toBe("PR #12 merged");
    expect(words(at({ pushed: true, unpushed: 1, pr: pr({ state: "merged" }) }))).toBe("PR #12 merged · 1 commit not pushed");
    expect(words(at({ pushed: true, pr: pr({ state: "closed" }) }))).toBe("PR #12 closed");
  });
});


describe("checksPending", () => {
  it("is true only for an open pull request whose checks still run", () => {
    expect(checksPending(at({ pr: pr({ checks: "pending" }) }))).toBe(true);
    expect(checksPending(at({ pr: pr({ checks: "pending", state: "merged" }) }))).toBe(false);
    expect(checksPending(at({ pr: pr({ checks: "passing" }) }))).toBe(false);
    expect(checksPending(at())).toBe(false);
    expect(checksPending(undefined)).toBe(false);
  });
});

describe("ShipLine", () => {
  it("links a merged pull request to GitHub", async () => {
    answer(at({ pushed: true, pr: pr({ state: "merged" }) }));
    await renderApp(<ShipLine workspace="w1" enabled />);
    const link = await screen.findByRole("link", { name: /PR #12 merged/ });
    expect(link.getAttribute("href")).toBe("https://github.com/o/r/pull/12");
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.getAttribute("title")).toContain("Fix the login form");
    expect(screen.queryByRole("button", { name: "Archive fix login: its pull request merged" })).toBeNull();
  });

  it("offers no archive where this machine cannot archive, and shows nothing until there is something to say", async () => {
    const calls = answer(at({ pushed: true, pr: pr({ state: "merged" }) }));
    const { unmount } = await renderApp(<ShipLine workspace="w1" enabled />);
    await screen.findByRole("link", { name: /PR #12 merged/ });
    expect(screen.queryByRole("button", { name: /Archive/ })).toBeNull();
    expect(calls).toEqual(["/api/workspaces/w1/pr"]);
    unmount();

    answer(at());
    const view = await renderApp(<ShipLine workspace="w2" enabled />);
    await waitFor(() => expect(view.container.textContent).toBe(""));
  });

  it("reads nothing while not enabled", async () => {
    const calls = answer();
    await renderApp(<ShipLine workspace="w1" enabled={false} />);
    expect(calls).toEqual([]);
  });
});

describe("ShipChip", () => {
  const placed = (over: { relay?: true; factory?: FactoryRun; glyph?: Glyph } = {}): Located => {
    const machines = fleet([sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle")], settings());
    const found = locate(machines, "t1")!;
    return {
      ...found,
      ...(over.relay && { relay: true as const }),
      ...(over.glyph && { glyph: over.glyph }),
      workspace: { ...found.workspace, ...(over.factory && { factory: over.factory }) },
    };
  };
  const run = (prUrl?: string): FactoryRun => ({ run: "o__r__7__1", issue: 7, url: "https://github.com/o/r/issues/7", ...(prUrl && { prUrl }) });

  function failing(status: number): string[] {
    const urls: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        urls.push(url);
        return json(status, { error: "no" });
      }),
    );
    return urls;
  }

  it("shows each pull request's lead in its tone, linked to GitHub, titled with the pull request and its notes", async () => {
    const cases: [Shipping, string, string, string][] = [
      [at({ pushed: true, pr: pr({ checks: "passing", review: "required" }) }), "PR #12", "text-emerald-400", "Fix the login form · Checks pass · Review required"],
      [at({ pushed: true, unpushed: 2, pr: pr({ draft: true }) }), "Draft PR #12", "text-amber-300", "Fix the login form · 2 commits not pushed"],
      [at({ pushed: true, pr: pr({ state: "merged" }) }), "PR #12 merged", "text-violet-300", "Fix the login form"],
      [at({ pushed: true, pr: pr({ state: "closed" }) }), "PR #12 closed", "text-neutral-400", "Fix the login form"],
    ];
    for (const [shipping, lead, tone, title] of cases) {
      answer(shipping);
      const view = await renderApp(<ShipChip located={placed()} />);
      const link = await screen.findByRole("link", { name: lead });
      expect(link.getAttribute("href")).toBe("https://github.com/o/r/pull/12");
      expect(link.getAttribute("target")).toBe("_blank");
      expect(link.getAttribute("rel")).toBe("noreferrer");
      expect(link.getAttribute("title")).toBe(title);
      expect(link.className.split(" ")).toEqual(expect.arrayContaining([tone, "shrink-0", "text-xs"]));
      expect(link.querySelector("svg")).not.toBeNull();
      view.unmount();
    }
  });

  it("says No PR, titled with the branch and why, when the read finds no pull request", async () => {
    const cases: [Shipping, string][] = [
      [at({ pushed: true }), "Branch fix-login"],
      [at({ pushed: false, unpushed: 1 }), "Branch fix-login · not pushed"],
      [at({ pushed: true, unreachable: true }), "Branch fix-login · GitHub not reachable"],
    ];
    for (const [shipping, title] of cases) {
      answer(shipping);
      const view = await renderApp(<ShipChip located={placed()} />);
      const chip = await screen.findByText("No PR");
      expect(chip.getAttribute("title")).toBe(title);
      expect(chip.className.split(" ")).toEqual(expect.arrayContaining(["text-neutral-500", "shrink-0", "text-xs"]));
      expect(screen.queryByRole("link")).toBeNull();
      view.unmount();
    }
  });

  it("links the factory's pull request when the read finds none", async () => {
    answer(at({ pushed: true }));
    await renderApp(<ShipChip located={placed({ factory: run("https://github.com/o/r/pull/31") })} />);
    const link = await screen.findByRole("link", { name: "PR #31" });
    expect(link.getAttribute("href")).toBe("https://github.com/o/r/pull/31");
    expect(link.className.split(" ")).toContain("text-neutral-400");
    expect(screen.queryByText("No PR")).toBeNull();
  });

  it("shows nothing while the read is pending", async () => {
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>(() => {})));
    const view = await renderApp(<ShipChip located={placed({ factory: run("https://github.com/o/r/pull/31") })} />);
    await waitFor(() => expect(fetch).toHaveBeenCalled());
    expect(view.container.textContent).toBe("");
  });

  it("shows nothing after the read fails", async () => {
    const urls = failing(500);
    const view = await renderApp(<ShipChip located={placed({ factory: run() })} />);
    await waitFor(() => expect(urls).toEqual(["/api/workspaces/w1/pr"]));
    await act(() => new Promise((r) => setTimeout(r, 20)));
    expect(view.container.textContent).toBe("");
  });

  it("links the factory's pull request after the read fails", async () => {
    const urls = failing(500);
    await renderApp(<ShipChip located={placed({ factory: run("https://github.com/o/r/pull/31") })} />);
    const link = await screen.findByRole("link", { name: "PR #31" });
    expect(link.getAttribute("href")).toBe("https://github.com/o/r/pull/31");
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.className.split(" ")).toContain("text-neutral-400");
    expect(urls).toEqual(["/api/workspaces/w1/pr"]);
    expect(screen.queryByText("No PR")).toBeNull();
  });

  it("on a relay, links the factory's pull request and reads nothing", async () => {
    const urls = answer();
    await renderApp(<ShipChip located={placed({ relay: true, factory: run("https://github.com/o/r/pull/31") })} />);
    const link = await screen.findByRole("link", { name: "PR #31" });
    expect(link.getAttribute("href")).toBe("https://github.com/o/r/pull/31");
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.className.split(" ")).toContain("text-neutral-400");
    expect(urls).toEqual([]);
  });

  it("on a relay without the factory's pull request, shows nothing and reads nothing", async () => {
    const urls = answer();
    const view = await renderApp(<ShipChip located={placed({ relay: true, factory: run() })} />);
    await act(() => new Promise((r) => setTimeout(r, 20)));
    expect(view.container.textContent).toBe("");
    expect(urls).toEqual([]);
  });

  it("reads again when the terminal's glyph changes, and not on a render that changes nothing", async () => {
    const urls = answer(at({ pushed: true }), at({ pushed: true, pr: pr() }), at({ pushed: true }));
    let set!: (over: { glyph: Glyph; tick: number }) => void;
    function Host() {
      const [state, setState] = useState<{ glyph: Glyph; tick: number }>({ glyph: "working", tick: 0 });
      set = setState;
      return <ShipChip located={placed({ glyph: state.glyph })} />;
    }
    await renderApp(<Host />);
    await screen.findByText("No PR");
    expect(urls).toEqual(["/api/workspaces/w1/pr"]);
    act(() => set({ glyph: "working", tick: 1 }));
    await act(() => new Promise((r) => setTimeout(r, 20)));
    expect(urls).toHaveLength(1);
    act(() => set({ glyph: "ready", tick: 2 }));
    await screen.findByRole("link", { name: "PR #12" });
    expect(urls).toEqual(["/api/workspaces/w1/pr", "/api/workspaces/w1/pr"]);
  });

  it("reads again every CHECKS_EVERY while its checks are pending, and not once they settle", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const urls = answer(at({ pushed: true, pr: pr({ checks: "pending" }) }), at({ pushed: true, pr: pr({ checks: "passing" }) }));
      await renderApp(<ShipChip located={placed()} />);
      await screen.findByRole("link", { name: "PR #12" });
      expect(urls).toHaveLength(1);
      await act(() => vi.advanceTimersByTimeAsync(CHECKS_EVERY + 100));
      await waitFor(() => expect(screen.getByRole("link", { name: "PR #12" }).getAttribute("title")).toBe("Fix the login form · Checks pass"));
      expect(urls).toEqual(["/api/workspaces/w1/pr", "/api/workspaces/w1/pr"]);
      await act(() => vi.advanceTimersByTimeAsync(CHECKS_EVERY * 3));
      expect(urls).toHaveLength(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("is not read again once its owner answers 404", async () => {
    const urls = failing(404);
    let set!: (glyph: Glyph) => void;
    function Host() {
      const [glyph, setGlyph] = useState<Glyph>("working");
      set = setGlyph;
      return <ShipChip located={placed({ glyph })} />;
    }
    await renderApp(<Host />);
    await waitFor(() => expect(urls).toHaveLength(1));
    act(() => set("ready"));
    await act(() => new Promise((r) => setTimeout(r, 20)));
    expect(urls).toHaveLength(1);
  });
});
