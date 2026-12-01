import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeSocket } from "./test-utils";

beforeEach(() => {
  FakeSocket.install();
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function opened() {
  const socket = new FakeSocket("/api/x");
  const closes: { code: number; reason: string }[] = [];
  socket.onclose = (event) => closes.push(event);
  return { socket, closes };
}

describe("FakeSocket.close()", () => {
  it("closes an open socket as a browser does: closing at once, then a close event with 1005 after the handshake", () => {
    const { socket, closes } = opened();
    socket.open();

    socket.close();

    expect(socket.readyState).toBe(FakeSocket.CLOSING);
    expect(closes).toEqual([]);
    vi.advanceTimersByTime(0);
    expect(socket.readyState).toBe(FakeSocket.CLOSED);
    expect(closes).toEqual([{ code: 1005, reason: "" }]);
  });

  it("sends the code and reason it is given", () => {
    const { socket, closes } = opened();
    socket.open();

    socket.close(1000, "bye");
    vi.advanceTimersByTime(0);

    expect(closes).toEqual([{ code: 1000, reason: "bye" }]);
  });

  it("fails a socket still connecting, as a browser does: its close event says 1006", () => {
    const { socket, closes } = opened();

    socket.close();
    vi.advanceTimersByTime(0);

    expect(socket.readyState).toBe(FakeSocket.CLOSED);
    expect(closes).toEqual([{ code: 1006, reason: "" }]);
  });

  it("fires nothing for a socket already closing or closed", () => {
    const { socket, closes } = opened();
    socket.open();

    socket.close();
    socket.close();
    vi.advanceTimersByTime(0);
    socket.close();
    vi.advanceTimersByTime(0);

    expect(closes).toEqual([{ code: 1005, reason: "" }]);

    const ended = opened();
    ended.socket.end(1006);
    ended.socket.close();
    vi.advanceTimersByTime(0);
    expect(ended.closes).toEqual([{ code: 1006, reason: "" }]);
  });
});
