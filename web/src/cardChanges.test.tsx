import { act, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useOnScreen } from "./cardChanges";
import { useNow } from "./StepsPanel";

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("shared observers and clock", () => {
  it("shares one IntersectionObserver across many useOnScreen elements", () => {
    let created = 0;
    const observed = new Set<Element>();
    let fire: ((entries: IntersectionObserverEntry[]) => void) | undefined;
    class CountingObserver {
      constructor(cb: IntersectionObserverCallback) {
        created += 1;
        fire = (entries) => cb(entries, this as unknown as IntersectionObserver);
      }
      observe(el: Element) {
        observed.add(el);
      }
      unobserve(el: Element) {
        observed.delete(el);
      }
      disconnect() {
        observed.clear();
      }
    }
    vi.stubGlobal("IntersectionObserver", CountingObserver);

    function Item({ id }: { id: string }) {
      const [ref, onScreen] = useOnScreen<HTMLDivElement>();
      return (
        <div ref={ref} data-testid={id}>
          {onScreen ? "visible" : "hidden"}
        </div>
      );
    }

    const { unmount } = render(
      <>
        {Array.from({ length: 10 }, (_, i) => (
          <Item key={i} id={`item-${i}`} />
        ))}
      </>,
    );

    expect(created).toBe(1);
    expect(observed.size).toBe(10);
    const target = screen.getByTestId("item-3");
    act(() => {
      fire?.([{ target, isIntersecting: true } as unknown as IntersectionObserverEntry]);
    });
    expect(target.textContent).toBe("visible");
    expect(screen.getByTestId("item-4").textContent).toBe("hidden");

    unmount();
    expect(observed.size).toBe(0);
  });

  it("shares one interval across many useNow callers of the same period", () => {
    vi.useFakeTimers();
    const intervalSpy = vi.spyOn(globalThis, "setInterval");
    function Clock({ id }: { id: string }) {
      const now = useNow(30_000);
      return <span data-testid={id}>{now}</span>;
    }
    const { unmount } = render(
      <>
        {Array.from({ length: 10 }, (_, i) => (
          <Clock key={i} id={`c-${i}`} />
        ))}
      </>,
    );

    expect(intervalSpy).toHaveBeenCalledTimes(1);
    const before = screen.getByTestId("c-0").textContent;
    act(() => {
      vi.advanceTimersByTime(30_000);
    });
    expect(screen.getByTestId("c-0").textContent).not.toBe(before);
    expect(screen.getByTestId("c-9").textContent).toBe(screen.getByTestId("c-0").textContent);
    unmount();
  });
});
