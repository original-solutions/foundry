import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RepoPicker } from "./RepoPicker";
import { ME } from "./test-fixtures";
import { endTest, fakeDaemon, json, renderApp } from "./test-utils";

const repo = (name: string, pushed_at: string | null, owner = "octo", hidden = false) => ({ owner, name, default_branch: "main", private: hidden, pushed_at });
const REPOS = "POST /api/machines/:id/github/repos";
const bodyOf = (init: RequestInit) => JSON.parse(String(init.body)) as { login: string; page: number };

const box = () => screen.getByRole("combobox", { name: "Search repos" });
const rows = () => screen.queryAllByRole("option").map((row) => row.textContent);
const highlighted = () => {
  const id = box().getAttribute("aria-activedescendant");
  return id === null ? null : document.getElementById(id)?.textContent;
};

async function show(logins = ["octo"], over: { onPick?: (repo: unknown) => void; busy?: boolean } = {}) {
  return renderApp(<RepoPicker machine={ME} logins={logins} busy={over.busy ?? false} onPick={over.onPick ?? (() => {})} />);
}

describe("the repo dropdown", () => {
  afterEach(endTest);

  const two = () => json(200, { repos: [repo("shop", "2026-09-03T00:00:00Z"), repo("Blog", "2026-09-02T00:00:00Z", "Acme", true), repo("old", null)], next: null });

  it("is a labelled listbox behind a button, with its search field focused", async () => {
    const fake = fakeDaemon({ [REPOS]: two });
    await show();
    await waitFor(() => expect(rows()).toHaveLength(3));

    expect(fake.reads).toEqual([{ url: `/api/machines/${ME}/github/repos`, method: "POST", body: { login: "octo", page: 1 } }]);
    expect(box()).toBe(document.activeElement);
    const list = screen.getByRole("listbox", { name: "Repos" });
    expect(box().getAttribute("aria-controls")).toBe(list.id);
    expect(box().getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByRole("button", { name: "Choose a repo" }).getAttribute("aria-haspopup")).toBe("listbox");
    expect(screen.getAllByRole("option").map((row) => row.getAttribute("aria-selected"))).toEqual(["true", "false", "false"]);
    expect(screen.getByText("Missing a repo? Its organisation may need to approve GitHub CLI.")).toBeDefined();
  });

  it("filters on owner and name without regard to case, and says when nothing matches", async () => {
    fakeDaemon({ [REPOS]: two });
    await show();
    await waitFor(() => expect(rows()).toHaveLength(3));

    expect(screen.getByRole("status").textContent).toBe("3 repos");
    fireEvent.change(box(), { target: { value: "aCmE/bL" } });
    expect(rows()).toEqual(["Acme/BlogPrivate"]);
    expect(screen.getByRole("status").textContent).toBe("1 repo");
    fireEvent.change(box(), { target: { value: "SHOP" } });
    expect(rows()).toEqual(["octo/shop"]);
    fireEvent.change(box(), { target: { value: "nope" } });
    expect(rows()).toEqual([]);
    expect(screen.getByRole("status").textContent).toBe("No repo matches “nope”.");
  });

  it("says when its logins can push to no repo", async () => {
    fakeDaemon({ [REPOS]: () => json(200, { repos: [], next: null }) });
    await show(["octo", "work"]);
    await waitFor(() => expect(screen.getByRole("status").textContent).toBe("No repos octo or work can push to."));
  });

  it("moves with the arrow keys, round the ends, and picks with Enter", async () => {
    fakeDaemon({ [REPOS]: two });
    const onPick = vi.fn();
    await show(["octo"], { onPick });
    await waitFor(() => expect(highlighted()).toBe("octo/shop"));

    fireEvent.keyDown(box(), { key: "ArrowDown" });
    expect(highlighted()).toBe("Acme/BlogPrivate");
    fireEvent.keyDown(box(), { key: "ArrowUp" });
    fireEvent.keyDown(box(), { key: "ArrowUp" });
    expect(highlighted()).toBe("octo/old");
    fireEvent.keyDown(box(), { key: "ArrowDown" });
    fireEvent.keyDown(box(), { key: "ArrowDown" });
    fireEvent.keyDown(box(), { key: "Enter" });
    expect(onPick).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ owner: "Acme", name: "Blog", login: "octo" }));
  });

  it("closes on Escape with focus on its button, which opens it again", async () => {
    fakeDaemon({ [REPOS]: two });
    await show();
    await waitFor(() => expect(rows()).toHaveLength(3));

    fireEvent.keyDown(box(), { key: "Escape" });
    const button = screen.getByRole("button", { name: "Choose a repo" });
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(button).toBe(document.activeElement);
    expect(button.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(button);
    expect(box()).toBe(document.activeElement);
    expect(rows()).toHaveLength(3);
  });

  it("does not pick while a pick is on its way", async () => {
    fakeDaemon({ [REPOS]: two });
    const onPick = vi.fn();
    await show(["octo"], { onPick, busy: true });
    await waitFor(() => expect(rows()).toHaveLength(3));
    fireEvent.click(screen.getAllByRole("option")[0]);
    fireEvent.keyDown(box(), { key: "Enter" });
    expect(onPick).not.toHaveBeenCalled();
  });

  it("merges every login's repos by last push and names each row's login", async () => {
    fakeDaemon({
      [REPOS]: (init) =>
        bodyOf(init).login === "octo"
          ? json(200, { repos: [repo("new", "2026-09-09T00:00:00Z"), repo("old", "2026-01-01T00:00:00Z")], next: null })
          : json(200, { repos: [repo("middle", "2026-05-05T00:00:00Z", "hubot")], next: null }),
    });
    await show(["octo", "hubot"]);
    await waitFor(() => expect(rows()).toEqual(["octo/newocto", "hubot/middlehubot", "octo/oldocto"]));
  });

  it("shows the first page at once, and a later page joins without moving the highlighted row", async () => {
    let second: (answer: Response) => void = () => {};
    const fake = fakeDaemon({
      [REPOS]: (init) =>
        bodyOf(init).page === 1 ? json(200, { repos: [repo("a", "2026-09-09T00:00:00Z"), repo("b", "2026-09-01T00:00:00Z")], next: 2 }) : new Promise<Response>((resolve) => (second = resolve)),
    });
    await show();
    await waitFor(() => expect(rows()).toEqual(["octo/a", "octo/b"]));
    fireEvent.keyDown(box(), { key: "ArrowDown" });
    expect(highlighted()).toBe("octo/b");

    await act(async () => second(json(200, { repos: [repo("between", "2026-09-05T00:00:00Z"), repo("c", null)], next: null })));
    await waitFor(() => expect(rows()).toEqual(["octo/a", "octo/between", "octo/b", "octo/c"]));
    expect(highlighted()).toBe("octo/b");
    expect(fake.reads.map((c) => (c.body as { page: number }).page)).toEqual([1, 2]);
  });

  it("keeps the first row highlighted when a newer repo joins above it", async () => {
    let second: (answer: Response) => void = () => {};
    fakeDaemon({
      [REPOS]: (init) => (bodyOf(init).login === "octo" ? json(200, { repos: [repo("a", "2026-09-01T00:00:00Z")], next: null }) : new Promise<Response>((resolve) => (second = resolve))),
    });
    await show(["octo", "hubot"]);
    await waitFor(() => expect(highlighted()).toBe("octo/aocto"));

    await act(async () => second(json(200, { repos: [repo("newer", "2026-09-09T00:00:00Z", "hubot")], next: null })));
    await waitFor(() => expect(rows()).toEqual(["hubot/newerhubot", "octo/aocto"]));
    expect(highlighted()).toBe("octo/aocto");
  });

  describe("with rows 20 high in a list 50 high", () => {
    const offset = (row: HTMLElement) => [...(row.parentElement?.children ?? [])].indexOf(row) * 20;
    const list = () => screen.getByRole("listbox", { name: "Repos" });
    const inView = () => offset(screen.getByRole("option", { selected: true })) - list().scrollTop;
    const press = (key: string, times = 1) => {
      for (let n = 0; n < times; n += 1) fireEvent.keyDown(box(), { key });
    };
    const day = (n: number) => `2026-09-${String(n).padStart(2, "0")}T00:00:00Z`;
    const six = [9, 8, 7, 6, 5, 4].map((n) => repo(`r${n}`, day(n)));

    beforeEach(() => {
      vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(function (this: HTMLElement) {
        return offset(this);
      });
      vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(20);
      vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(50);
    });
    afterEach(() => vi.restoreAllMocks());

    it("leaves the highlighted row where it is when a page joins above it", async () => {
      let second: (answer: Response) => void = () => {};
      fakeDaemon({ [REPOS]: (init) => (bodyOf(init).page === 1 ? json(200, { repos: six, next: 2 }) : new Promise<Response>((resolve) => (second = resolve))) });
      await show();
      await waitFor(() => expect(rows()).toHaveLength(6));
      press("ArrowDown", 3);
      press("ArrowUp");
      const before = inView();
      expect(list().scrollTop).toBe(30);

      await act(async () => second(json(200, { repos: [repo("x", day(20)), repo("y", day(19))], next: null })));
      await waitFor(() => expect(rows()).toHaveLength(8));
      expect(highlighted()).toBe("octo/r7");
      expect(inView()).toBe(before);
      expect(list().scrollTop).toBe(70);
    });

    it("scrolls just far enough to keep the highlighted row in view", async () => {
      fakeDaemon({ [REPOS]: () => json(200, { repos: six, next: null }) });
      await show();
      await waitFor(() => expect(rows()).toHaveLength(6));
      press("ArrowDown");
      expect(list().scrollTop).toBe(0);
      press("ArrowDown");
      expect(list().scrollTop).toBe(10);
      press("ArrowUp");
      expect(list().scrollTop).toBe(10);
      press("ArrowUp");
      expect(list().scrollTop).toBe(0);
      press("ArrowUp");
      expect(list().scrollTop).toBe(70);
    });
  });

  it("reads on past an empty page that has another after it", async () => {
    fakeDaemon({ [REPOS]: (init) => (bodyOf(init).page === 1 ? json(200, { repos: [], next: 2 }) : json(200, { repos: [repo("found", null)], next: null })) });
    await show();
    await waitFor(() => expect(rows()).toEqual(["octo/found"]));
  });

  it("keeps what it read when a page fails, says why, and reads on from that page", async () => {
    let broken = true;
    const fake = fakeDaemon({
      [REPOS]: (init) => {
        if (bodyOf(init).page === 1) return json(200, { repos: [repo("a", "2026-09-09T00:00:00Z")], next: 2 });
        return broken ? json(502, { error: "GitHub did not answer" }) : json(200, { repos: [repo("b", null)], next: null });
      },
    });
    await show();
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("GitHub did not answer");
    expect(rows()).toEqual(["octo/a"]);

    broken = false;
    fireEvent.click(within(alert).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(rows()).toEqual(["octo/a", "octo/b"]));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(fake.reads.map((c) => (c.body as { page: number }).page)).toEqual([1, 2, 2]);
  });
});
