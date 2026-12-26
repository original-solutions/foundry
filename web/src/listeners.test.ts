import { describe, expect, it, vi } from "vitest";
import { createListeners } from "./listeners";

describe("createListeners", () => {
  it("tells each listener once, in the order they subscribed", () => {
    const { subscribe, tell } = createListeners();
    const told: string[] = [];
    subscribe(() => told.push("first"));
    subscribe(() => told.push("second"));
    tell();
    expect(told).toEqual(["first", "second"]);
  });

  it("tells no listener that has left, and one that leaves twice changes nothing", () => {
    const { subscribe, tell } = createListeners();
    const [gone, stays] = [vi.fn(), vi.fn()];
    const leave = subscribe(gone);
    subscribe(stays);
    leave();
    leave();
    tell();
    expect(gone).not.toHaveBeenCalled();
    expect(stays).toHaveBeenCalledOnce();
  });

  it("says whether anyone listens", () => {
    const { subscribe, any } = createListeners();
    expect(any()).toBe(false);
    const leave = subscribe(() => {});
    expect(any()).toBe(true);
    leave();
    expect(any()).toBe(false);
  });

  it("keeps each store's listeners apart", () => {
    const [one, other] = [createListeners(), createListeners()];
    const heard = vi.fn();
    one.subscribe(heard);
    other.tell();
    expect(heard).not.toHaveBeenCalled();
    expect(other.any()).toBe(false);
  });
});
