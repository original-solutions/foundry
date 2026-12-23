import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LinkBanner, Unreachable } from "./Connection";
import type { Link } from "./useFleet";
import { expectButtonShape } from "./test-utils";

const T0 = new Date("2026-11-20T09:00:00Z").getTime();

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
});
afterEach(() => vi.useRealTimers());

const link = (over: Partial<Link> = {}): Link => ({ tries: 0, retry: vi.fn(), ...over });

describe("Unreachable", () => {
  it("says the daemon cannot be reached, where it was looked for, how often it was tried, and counts down to the next try", () => {
    const retry = vi.fn();
    render(<Unreachable link={link({ lostAt: T0 - 20_000, retryAt: T0 + 2_000, tries: 3, retry })} />);

    expect(screen.getByRole("heading", { name: "Can't reach the daemon" })).toBeDefined();
    expect(screen.getByText(location.host)).toBeDefined();
    expect(screen.getByText("Tried 3 times over 20 s")).toBeDefined();
    expect(screen.getByText("Next try in 2 s")).toBeDefined();

    act(() => vi.advanceTimersByTime(1000));
    expect(screen.getByText("Next try in 1 s")).toBeDefined();
    act(() => vi.advanceTimersByTime(1000));
    expect(screen.getByText("Trying…")).toBeDefined();

    fireEvent.click(screen.getByRole("button", { name: "Try now" }));
    expect(retry).toHaveBeenCalled();
  });

  it("says it is trying while a try is under way", () => {
    render(<Unreachable link={link({ lostAt: T0, tries: 1 })} />);
    expect(screen.getByText("Trying…")).toBeDefined();
    expect(screen.getByText(/Tried once/)).toBeDefined();
  });
});

describe("LinkBanner", () => {
  it("shows nothing while the link is live", () => {
    const { container } = render(<LinkBanner link={link()} />);
    expect(container.textContent).toBe("");
  });

  it("says since when the page shows the daemon's last word, and offers to try now", () => {
    const retry = vi.fn();
    render(<LinkBanner link={link({ lostAt: T0 - 12_000, retryAt: T0 + 3_000, tries: 4, retry })} />);

    const banner = screen.getByRole("status");
    expect(banner.textContent).toContain("Lost the daemon 12 s ago");
    expect(banner.textContent).toContain("what it last said");
    expect(banner.textContent).toContain("Retrying in 3 s");
    expectButtonShape(screen.getByRole("button", { name: "Try now" }));
    fireEvent.click(screen.getByRole("button", { name: "Try now" }));
    expect(retry).toHaveBeenCalled();
  });

  it("over a remembered fleet, waits a second before saying it is still connecting, so a quick answer shows no line at all", () => {
    render(<LinkBanner link={link()} remembered={T0 - 240_000} />);
    expect(screen.queryByRole("status")).toBeNull();

    act(() => vi.advanceTimersByTime(1_000));
    const line = screen.getByRole("status");
    expect(line.textContent).toContain("Connecting");
    expect(line.textContent).toContain("last saw 4 min ago");
    expect(line.className).not.toMatch(/amber/);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("over a remembered fleet the daemon has not answered, says it cannot be reached and offers to try now", () => {
    const retry = vi.fn();
    render(<LinkBanner link={link({ lostAt: T0 - 5_000, retryAt: T0 + 2_000, tries: 2, retry })} remembered={T0 - 240_000} />);

    const line = screen.getByRole("status");
    expect(line.textContent).toContain(`Can't reach the daemon at ${location.host}`);
    expect(line.textContent).toContain("last saw 4 min ago");
    expect(line.textContent).toContain("Retrying in 2 s");
    fireEvent.click(screen.getByRole("button", { name: "Try now" }));
    expect(retry).toHaveBeenCalled();
  });

  it("says once that it is back and for how long it was gone, then goes", () => {
    const { rerender } = render(<LinkBanner link={link({ lostAt: T0, retryAt: T0 + 500, tries: 1 })} />);
    rerender(<LinkBanner link={link({ back: { after: 14_000, at: T0 + 14_000 } })} />);

    expect(screen.getByRole("status").textContent).toContain("Back after 14 s");
    act(() => vi.advanceTimersByTime(4_000));
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("after a restart, names who it still waits to hear from instead of saying all is live", () => {
    const back = { after: 2_000, at: T0 };
    const { rerender } = render(<LinkBanner link={link({ back })} awaited={{ machines: ["rack-1", "rack-2", "rack-3", "air"], projects: ["demo"] }} />);
    const said = () => screen.getByRole("status").textContent;
    expect(said()).toBe("Back after 2 s. Waiting to hear from rack-1, rack-2 and 2 more again. Until then the page shows what they last said.");
    act(() => vi.advanceTimersByTime(10_000));
    expect(said()).toContain("Waiting to hear");

    rerender(<LinkBanner link={link({ back })} awaited={{ machines: [], projects: ["demo"] }} />);
    expect(said()).toBe("Back after 2 s. Waiting to hear from the factory of demo. Until then the page shows what it last said.");
  });

  it("says all is live once the last one answers, however long that took, then goes", () => {
    const back = { after: 2_000, at: T0 };
    const { rerender } = render(<LinkBanner link={link({ back })} awaited={{ machines: ["rack-1"], projects: [] }} />);
    act(() => vi.advanceTimersByTime(6_000));
    rerender(<LinkBanner link={link({ back })} awaited={{ machines: [], projects: [] }} />);
    expect(screen.getByRole("status").textContent).toBe("Back after 2 s. Everything is live again.");
    act(() => vi.advanceTimersByTime(3_999));
    expect(screen.queryByRole("status")).not.toBeNull();
    act(() => vi.advanceTimersByTime(1));
    expect(screen.queryByRole("status")).toBeNull();
  });

  it.each([
    [[], ["demo"], "The factory of demo did not report. Everything else is live again."],
    [["rack-1"], ["demo", "tools"], "rack-1 did not come back, and the factory of demo and tools did not report. Everything else is live again."],
  ])("names a factory that did not report: %o %o", (machines, projects, said) => {
    render(<LinkBanner link={link({ back: { after: 2_000, at: T0 - 20_000 } })} missed={{ at: T0, machines, projects }} />);
    expect(screen.getByRole("status").textContent).toBe(said);
  });

  it("says which machine did not come back, then goes", () => {
    render(<LinkBanner link={link({ back: { after: 2_000, at: T0 - 20_000 } })} missed={{ at: T0, machines: ["rack-1", "air"], projects: [] }} />);
    expect(screen.getByRole("status").textContent).toBe("rack-1 and air did not come back. Everything else is live again.");
    act(() => vi.advanceTimersByTime(4_000));
    expect(screen.queryByRole("status")).toBeNull();
  });
});
