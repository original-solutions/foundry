import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Defined, GENERATION, Term } from "./Term";

const describedBy = (el: HTMLElement) =>
  (el.getAttribute("aria-describedby") ?? "")
    .split(" ")
    .map((id) => document.getElementById(id)?.textContent ?? "")
    .join(" ");

const term = () => screen.getByRole("button", { name: "generation" });
const shown = () => screen.queryByRole("tooltip");

afterEach(() => vi.useRealTimers());

function tap(target: Element) {
  fireEvent.pointerDown(target, { pointerType: "touch" });
  fireEvent.click(target, { detail: 1 });
}

describe("Term", () => {
  it("is a dotted-underlined word whose accessible description is its definition, shown only on demand", () => {
    render(<Term word="generation" definition={GENERATION} />);
    expect(term().className).toContain("decoration-dotted");
    expect(describedBy(term())).toBe(GENERATION);
    expect(shown()).toBeNull();
  });

  it("defines generation as how many times the lease has been taken, kept by a renewal and raised by a takeover", () => {
    expect(GENERATION).toBe("Generation: how many times this project's lease has been taken. The machine holding it renews it every minute without changing the number; it goes up by one each time a machine takes it over.");
  });

  it("shows its definition while a mouse hovers it", () => {
    vi.useFakeTimers();
    render(<Term word="generation" definition={GENERATION} />);
    fireEvent.pointerEnter(term(), { pointerType: "mouse" });
    expect(shown()?.textContent).toBe(GENERATION);
    fireEvent.pointerLeave(term(), { pointerType: "mouse" });
    act(() => vi.advanceTimersByTime(1000));
    expect(shown()).toBeNull();
  });

  it("stays while the mouse moves from the word onto the definition, and goes when it leaves that", () => {
    vi.useFakeTimers();
    render(<Term word="generation" definition={GENERATION} />);
    fireEvent.pointerEnter(term(), { pointerType: "mouse" });
    fireEvent.pointerLeave(term(), { pointerType: "mouse" });
    fireEvent.pointerEnter(shown()!, { pointerType: "mouse" });
    act(() => vi.advanceTimersByTime(1000));
    fireEvent.pointerDown(shown()!, { pointerType: "mouse" });
    expect(shown()?.textContent).toBe(GENERATION);
    expect(shown()?.className).not.toContain("pointer-events-none");
    fireEvent.pointerLeave(shown()!, { pointerType: "mouse" });
    act(() => vi.advanceTimersByTime(1000));
    expect(shown()).toBeNull();
  });

  it("shows its definition while it has the keyboard focus, and Escape hides it", () => {
    render(<Term word="generation" definition={GENERATION} />);
    act(() => term().focus());
    expect(shown()?.textContent).toBe(GENERATION);
    fireEvent.keyDown(document, { key: "Escape" });
    expect(shown()).toBeNull();
    fireEvent.click(term(), { detail: 0 });
    expect(shown()).not.toBeNull();
    act(() => term().blur());
    expect(shown()).toBeNull();
  });

  it("keeps its definition up when the page scrolls the focused word into view, and drops it when a scroll moves a hovered one", () => {
    render(<Term word="generation" definition={GENERATION} />);
    act(() => term().focus());
    fireEvent.scroll(window);
    expect(shown()?.textContent).toBe(GENERATION);
    act(() => term().blur());
    fireEvent.pointerEnter(term(), { pointerType: "mouse" });
    fireEvent.scroll(window);
    expect(shown()).toBeNull();
  });

  it("toggles its definition on a tap, and a tap elsewhere hides it", () => {
    render(
      <>
        <Term word="generation" definition={GENERATION} />
        <p>elsewhere</p>
      </>,
    );
    tap(term());
    expect(shown()?.textContent).toBe(GENERATION);
    tap(term());
    expect(shown()).toBeNull();
    tap(term());
    fireEvent.pointerDown(screen.getByText("elsewhere"), { pointerType: "touch" });
    expect(shown()).toBeNull();
  });

  it("keeps its definition up when a mouse that hovers it clicks it", () => {
    render(<Term word="generation" definition={GENERATION} />);
    fireEvent.pointerEnter(term(), { pointerType: "mouse" });
    fireEvent.pointerDown(term(), { pointerType: "mouse" });
    fireEvent.click(term(), { detail: 1 });
    expect(shown()).not.toBeNull();
  });
});

describe("Defined", () => {
  it("turns the word generation in a line into the term and keeps the line's text", () => {
    const { container } = render(<Defined text="Holds the lease at generation 6, on trilogy-mac" />);
    expect(container.textContent).toBe("Holds the lease at generation 6, on trilogy-mac");
    expect(describedBy(term())).toBe(GENERATION);
  });

  it("leaves a line without the word as plain text", () => {
    const { container } = render(<Defined text="GitHub credential: app foundry-app" />);
    expect(container.textContent).toBe("GitHub credential: app foundry-app");
    expect(screen.queryByRole("button")).toBeNull();
  });
});
