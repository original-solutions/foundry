import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { CatchBoundary } from "@tanstack/react-router";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { StrictMode, type ComponentType, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { reloadIfStale } from "./fresh";
import { lazyPart } from "./lazyPart";
import { PageError } from "./PageError";

vi.mock("./fresh", () => ({ reloadIfStale: vi.fn() }));

type Greeting = ComponentType<{ name: string }>;

const Hello: Greeting = ({ name }) => <p>Hello {name}</p>;

const gone = () => new TypeError("Failed to fetch dynamically imported module");

function pending() {
  let resolve!: (part: Greeting) => void;
  let reject!: (error: unknown) => void;
  const load = vi.fn(
    () =>
      new Promise<Greeting>((yes, no) => {
        resolve = yes;
        reject = no;
      }),
  );
  return { load, resolve: (part: Greeting) => act(async () => resolve(part)), reject: (error: unknown) => act(async () => reject(error)) };
}

const inBoundary = (ui: ReactNode) => (
  <QueryClientProvider client={new QueryClient()}>
    <CatchBoundary getResetKey={() => "page"} errorComponent={PageError}>
      {ui}
    </CatchBoundary>
  </QueryClientProvider>
);

beforeEach(() => {
  vi.mocked(reloadIfStale).mockReset().mockResolvedValue(false);
  vi.spyOn(console, "error").mockImplementation(() => {});
  vi.spyOn(console, "warn").mockImplementation(() => {});
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("lazyPart", () => {
  it("draws nothing while the part loads, and the part with its props once it has", async () => {
    const { load, resolve } = pending();
    const Part = lazyPart(load);
    const { container, rerender } = render(<Part name="Ada" />);
    expect(container.innerHTML).toBe("");

    await resolve(Hello);
    expect(screen.getByText("Hello Ada")).toBeDefined();

    rerender(<Part name="Grace" />);
    expect(screen.getByText("Hello Grace")).toBeDefined();
    expect(load).toHaveBeenCalledOnce();
  });

  it("draws the part in the first render once preload has resolved", async () => {
    const load = vi.fn(async () => Hello);
    const Part = lazyPart(load);
    await Part.preload();

    const frames: string[] = [];
    const Watch = () => <div ref={(node) => void (node && frames.push(node.innerHTML))}><Part name="Ada" /></div>;
    render(<Watch />);

    expect(frames).toEqual(["<p>Hello Ada</p>"]);
    expect(load).toHaveBeenCalledOnce();
  });

  it("loads once for a preload, a part drawn meanwhile and a strict render", async () => {
    const { load, resolve } = pending();
    const Part = lazyPart(load);
    const early = Part.preload();
    render(<StrictMode><Part name="Ada" /></StrictMode>);
    await resolve(Hello);
    await early;
    expect(screen.getByText("Hello Ada")).toBeDefined();
    expect(load).toHaveBeenCalledOnce();
  });

  it("draws nothing and does not load again when the page reloads for a newer build", async () => {
    vi.mocked(reloadIfStale).mockResolvedValue(true);
    const { load, reject } = pending();
    const Part = lazyPart(load);
    const { container, rerender } = render(inBoundary(<Part name="Ada" />));

    await reject(gone());
    rerender(inBoundary(<Part name="Grace" />));

    expect(reloadIfStale).toHaveBeenCalledOnce();
    expect(container.innerHTML).toBe("");
    expect(load).toHaveBeenCalledOnce();
  });

  it("draws nothing while it asks whether a newer build is served", async () => {
    vi.mocked(reloadIfStale).mockReturnValue(new Promise(() => {}));
    const { load, reject } = pending();
    const Part = lazyPart(load);
    const { container } = render(inBoundary(<Part name="Ada" />));
    await reject(gone());
    expect(reloadIfStale).toHaveBeenCalledOnce();
    expect(container.innerHTML).toBe("");
  });

  it("gives the import's error to the nearest boundary when the page is not stale, and Try again loads it again", async () => {
    const load = vi.fn<() => Promise<Greeting>>().mockRejectedValueOnce(gone()).mockRejectedValueOnce(gone()).mockResolvedValue(Hello);
    const Part = lazyPart(load);
    render(inBoundary(<Part name="Ada" />));

    expect((await screen.findByRole("alert")).textContent).toContain("Failed to fetch dynamically imported module");
    expect(load).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await vi.waitFor(() => expect(load).toHaveBeenCalledTimes(2));
    expect(await screen.findByRole("alert")).toBeDefined();

    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Hello Ada")).toBeDefined();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(load).toHaveBeenCalledTimes(3);
  });

  it("gives the error to the boundary after 5 seconds when the daemon does not answer, and ends the question", async () => {
    vi.useFakeTimers();
    let asked: AbortSignal | undefined;
    vi.mocked(reloadIfStale).mockImplementation((_, signal) => {
      asked = signal;
      return new Promise((resolve) => signal?.addEventListener("abort", () => resolve(false)));
    });
    const { load, reject } = pending();
    const Part = lazyPart(load);
    render(inBoundary(<Part name="Ada" />));
    await reject(gone());

    await act(() => vi.advanceTimersByTimeAsync(4_999));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(asked?.aborted).toBe(false);

    await act(() => vi.advanceTimersByTimeAsync(1));
    expect(screen.getByRole("alert").textContent).toContain("Failed to fetch dynamically imported module");
    expect(asked?.aborted).toBe(true);
  });

  it("draws the part when another load brings it while it asks", async () => {
    let answer!: (reloading: boolean) => void;
    vi.mocked(reloadIfStale).mockReturnValue(new Promise((resolve) => (answer = resolve)));
    const load = vi.fn<() => Promise<Greeting>>().mockRejectedValueOnce(gone()).mockResolvedValue(Hello);
    const Part = lazyPart(load);
    render(inBoundary(<Part name="Ada" />));
    await vi.waitFor(() => expect(reloadIfStale).toHaveBeenCalledOnce());

    await Part.preload();
    await act(async () => answer(false));

    expect(screen.getByText("Hello Ada")).toBeDefined();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("does not ask to reload for a part that was left before its load failed", async () => {
    const { load, reject } = pending();
    const Part = lazyPart(load);
    render(<Part name="Ada" />).unmount();
    await reject(gone());
    expect(reloadIfStale).not.toHaveBeenCalled();
  });

  it("does not reload for a failed preload, and drawing the part loads it again", async () => {
    const load = vi.fn<() => Promise<Greeting>>().mockRejectedValueOnce(gone()).mockResolvedValue(Hello);
    const Part = lazyPart(load);
    await expect(Part.preload()).rejects.toThrow("Failed to fetch");
    expect(reloadIfStale).not.toHaveBeenCalled();

    render(<Part name="Ada" />);
    expect(await screen.findByText("Hello Ada")).toBeDefined();
    expect(load).toHaveBeenCalledTimes(2);
  });
});
