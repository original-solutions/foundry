import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FactoryStatus } from "../api";
import type { QueueLine } from "../generated/wire";
import { factoryStatus } from "../test-fixtures";
import { type Call, fakeDaemon, json, type Reply } from "../test-utils";
import { queueLines } from "./queueLine";
import { QueueLines } from "./QueueLines";

const alpha = { id: "p 1", name: "alpha" };
const beta = { id: "p2", name: "beta" };
const STOPPED = "Stopped: lint did not run on a foundry-queue/ branch.";
const stopped: QueueLine = { line: STOPPED, try_again: true };

const status = (project: string, queue?: QueueLine, pass = 1): FactoryStatus => ({ ...factoryStatus(project, {})[project], pass, ...(queue && { queue }) });

const of = (...all: FactoryStatus[]) => Object.fromEntries(all.map((s) => [s.project, s]));

function head(factory: Record<string, FactoryStatus>, projects = [alpha]) {
  const client = new QueryClient({ defaultOptions: { mutations: { retry: false } } });
  const ui = (now: Record<string, FactoryStatus>) => (
    <QueryClientProvider client={client}>
      <QueueLines lines={queueLines(now, projects, {})} />
    </QueryClientProvider>
  );
  const shown = render(ui(factory));
  return { ...shown, now: (next: Record<string, FactoryStatus>) => shown.rerender(ui(next)) };
}

const posts = (calls: Call[]) => calls.filter((c) => c.method === "POST");
const again = () => screen.getByRole<HTMLButtonElement>("button", { name: "Try again" });

function answering(reply: Reply) {
  const daemon = fakeDaemon({ "POST /api/projects/p%201/merge-queue/try-again": reply });
  return () => posts(daemon.reads);
}

afterEach(() => vi.unstubAllGlobals());

describe("the merge queue's lines", () => {
  it("are none while no project's queue has something to say", () => {
    expect(queueLines(undefined, [alpha], {})).toEqual([]);
    expect(queueLines(of(status("p 1"), status("p2", {})), [alpha, beta], {})).toEqual([]);
    expect(head(of(status("p 1", {}))).container.textContent).toBe("");
  });

  it("read as the daemon sent them, with no project name, when the board has one project", () => {
    expect(head(of(status("p 1", { line: "main is red: lint" }))).container.textContent).toBe("main is red: lint");
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("name their project when the board has two, even when only one has a line", () => {
    const shown = head(of(status("p 1", { line: "main is red: lint" }), status("p2")), [alpha, beta]);
    expect(shown.container.textContent).toBe("alpha: main is red: lint");
  });

  it("are one per project, in the projects' order", () => {
    const { container } = head(of(status("p2", { line: "Paused" }), status("p 1", { line: "main is red: lint" })), [alpha, beta]);
    expect([...container.querySelectorAll("[data-queue-head] > div")].map((row) => row.textContent)).toEqual(["alpha: main is red: lint", "beta: Paused"]);
  });

  it("leave out a project the filter hides, and then drop the name", () => {
    const factory = of(status("p 1", { line: "main is red: lint" }), status("p2", { line: "Paused" }));
    expect(queueLines(factory, [alpha, beta], { project: "p2" })).toMatchObject([{ project: "p2", name: undefined, line: "Paused" }]);
  });

  it("stay under a machine filter", () => {
    expect(queueLines(of(status("p2", { line: "Paused" })), [alpha, beta], { machine: "m9" })).toMatchObject([{ project: "p2", name: "beta", line: "Paused" }]);
  });
});

describe("Try again at the head of the column", () => {
  it("shows only when try_again is set", () => {
    const { now } = head(of(status("p 1", { line: STOPPED })));
    expect(screen.queryByRole("button")).toBeNull();
    now(of(status("p 1", stopped)));
    expect(again().textContent).toBe("Try again");
  });

  it("shows with no line too", () => {
    head(of(status("p 1", { try_again: true })));
    expect(again().disabled).toBe(false);
  });

  it("tells two projects' buttons apart by name", () => {
    head(of(status("p 1", stopped), status("p2", stopped)), [alpha, beta]);
    expect(screen.getAllByRole("button").map((b) => [b.textContent, b.getAttribute("aria-label")])).toEqual([
      ["Try again", "Try again: alpha"],
      ["Try again", "Try again: beta"],
    ]);
  });

  it("posts to its project with no body, and is locked while it does", async () => {
    let answer: (r: Response) => void = () => {};
    const sent = answering(() => new Promise<Response>((done) => (answer = done)));
    head(of(status("p 1", stopped)));
    fireEvent.click(again());
    const busy = await screen.findByRole<HTMLButtonElement>("button", { name: "Trying again…" });
    expect(busy.disabled).toBe(true);
    expect(sent()).toEqual([{ url: "/api/projects/p%201/merge-queue/try-again", method: "POST", body: undefined }]);
    answer(json(200, {}));
  });

  it("stays locked after the daemon took it until the factory's next pass", async () => {
    let answered = false;
    answering(() => {
      answered = true;
      return json(200, {});
    });
    const { now } = head(of(status("p 1", stopped)));
    fireEvent.click(again());
    await waitFor(() => expect(answered).toBe(true));
    await new Promise((done) => setTimeout(done, 20));
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Trying again…" }).disabled).toBe(true);
    now(of(status("p 1", stopped, 2)));
    expect(again().disabled).toBe(false);
  });

  it("shows a refusal in the daemon's words, and drops it on the next press", async () => {
    let refuse = true;
    answering(() => (refuse ? json(409, { error: "The queue is not stopped." }) : json(200, {})));
    head(of(status("p 1", stopped)));
    fireEvent.click(again());
    expect((await screen.findByRole("alert")).textContent).toBe("The queue is not stopped.");
    expect(again().disabled).toBe(false);
    refuse = false;
    fireEvent.click(again());
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });

  it("forgets a refusal once there is nothing left to try again", async () => {
    answering(() => json(409, { error: "The queue is not stopped." }));
    const { now, container } = head(of(status("p 1", stopped)));
    fireEvent.click(again());
    await screen.findByRole("alert");
    now(of(status("p 1", { line: "Paused" })));
    expect(container.textContent).toBe("Paused");
    now(of(status("p 1", stopped)));
    expect(within(container).queryByRole("alert")).toBeNull();
  });

  it("draws Try again in a row, so that a phone's flex-1 widens it and does not flatten it", () => {
    answering(() => json(200, {}));
    head(of(status("p 1", stopped)));
    const row = (again().parentElement as HTMLElement).className.split(" ");
    for (const look of ["flex", "w-full"]) expect(row).toContain(look);
    expect(row).not.toContain("flex-col");
    for (const look of ["h-[26px]", "max-md:h-10", "max-md:flex-1"]) expect(again().className).toContain(look);
  });
});
