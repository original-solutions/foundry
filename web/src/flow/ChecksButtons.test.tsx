import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { RunQueue } from "../generated/wire";
import { fakeDaemon, json } from "../test-utils";
import { look } from "./look";
import { QueueActions } from "./QueueActions";

const RUN = "o__r__42__1";
const RERUN = "Re-run checks";
const FIX = "Fix checks";
const REFUSAL = "GitHub refused to run the checks again: must have admin rights";
const red: RunQueue = { state: "out", head: "1".repeat(40), why: "the required check lint failed", checks_failed: true };
const scopes = () => [screen.getByRole("article"), screen.getByRole("complementary")];
const actions = (scope: HTMLElement) => [...(scope.querySelector("[data-actions]") as HTMLElement).children].map((child) => child.textContent);
const press = (name: string, scope = scopes()[0]!) => within(scope).getByRole<HTMLButtonElement>("button", { name });
const alerts = (scope: HTMLElement) => within(scope).queryAllByRole("alert");

function board(queue: RunQueue, conflict = false) {
  const client = new QueryClient({ defaultOptions: { mutations: { retry: false } } });
  const ui = (shown: RunQueue, conflicts: boolean) => {
    const buttons = (peek: boolean) => <QueueActions run={RUN} queue={shown} url="https://github.com/o/r/pull/7" pr={7} title="Fix login" peek={peek} conflict={conflicts} check={null} />;
    return (
      <QueryClientProvider client={client}>
        <article>{buttons(false)}</article>
        <aside>{buttons(true)}</aside>
      </QueryClientProvider>
    );
  };
  const { rerender } = render(ui(queue, conflict));
  return { arrives: (next: RunQueue, conflicts = false) => rerender(ui(next, conflicts)) };
}

function unanswered() {
  let answer: (reply: Response) => void = () => {};
  const reply = new Promise<Response>((resolve) => (answer = resolve));
  return { reply, answer: (r: Response) => answer(r) };
}

beforeEach(() => {
  fakeDaemon({});
});

afterEach(() => vi.unstubAllGlobals());

describe("the buttons of a card whose required check failed", () => {
  it("are beside Open PR on the card and in the peek", () => {
    board(red);
    for (const scope of scopes()) {
      expect(actions(scope)).toEqual([RERUN, FIX, "Open PR"]);
      for (const name of [RERUN, FIX]) {
        expect(press(name, scope).disabled).toBe(false);
        expect(press(name, scope).className).toBe(`${look(true)} gap-1.5 disabled:opacity-60`);
      }
    }
  });

  it.each([
    ["false", { ...red, checks_failed: false }],
    ["absent", { state: "out", head: red.head, why: red.why }],
  ] as [string, RunQueue][])("are not shown with checks_failed %s", (_name, queue) => {
    board(queue);
    for (const scope of scopes()) expect(actions(scope)).toEqual(["Open PR"]);
  });

  it("give way to Resolve conflicts while the pull request conflicts", () => {
    board(red, true);
    for (const scope of scopes()) expect(actions(scope)).toEqual(["Resolve conflicts", "Open PR"]);
  });

  it.each([
    [RERUN, "Re-running…", "Re-run asked", "rerun-checks", FIX],
    [FIX, "Resolving…", "Session asked", "fix-checks", RERUN],
  ])("%s posts once, reads %s, then %s", async (name, sending, sent, route, other) => {
    const { reply, answer } = unanswered();
    const daemon = fakeDaemon({}, reply);
    board(red);
    fireEvent.click(press(name));
    for (const scope of scopes()) await waitFor(() => expect(press(sending, scope).disabled).toBe(true));
    answer(json(200, { asked: true }));
    for (const scope of scopes()) {
      await waitFor(() => expect(press(sent, scope).disabled).toBe(true));
      expect(press(other, scope).disabled).toBe(false);
    }
    fireEvent.click(press(sent));
    expect(daemon.calls.map((c) => [c.method, c.url])).toEqual([["POST", `/api/factory/runs/${RUN}/${route}`]]);
  });

  it.each([RERUN, FIX])("%s shows a refusal under the buttons, and clears it on a retry", async (name) => {
    const { reply, answer } = unanswered();
    fakeDaemon({}, json(409, { error: REFUSAL }), reply);
    board(red);
    fireEvent.click(press(name));
    for (const scope of scopes()) {
      await waitFor(() => expect(alerts(scope).map((a) => a.textContent)).toEqual([REFUSAL]));
      expect(press(name, scope).disabled).toBe(false);
    }
    fireEvent.click(press(name, scopes()[1]));
    for (const scope of scopes()) await waitFor(() => expect(alerts(scope)).toEqual([]));
    await act(async () => answer(json(200, { asked: true })));
  });

  it("offer a new press when the check fails again after a re-run", async () => {
    fakeDaemon({}, json(200, { asked: true }));
    const { arrives } = board(red);
    fireEvent.click(press(RERUN));
    await waitFor(() => expect(press("Re-run asked").disabled).toBe(true));
    arrives({ state: "out", head: red.head, why: "lint has not finished" });
    for (const scope of scopes()) expect(actions(scope)).toEqual(["Open PR"]);
    arrives(red);
    for (const scope of scopes()) expect(press(RERUN, scope).disabled).toBe(false);
  });
});
