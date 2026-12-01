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

    expect(socket.live).toBe(true);
    socket.close();

    expect(socket.readyState).toBe(FakeSocket.CLOSING);
    expect(socket.live).toBe(false);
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

  it("fires one close when the server's close crosses the client's", () => {
    const { socket, closes } = opened();
    socket.open();

    socket.close();
    socket.end(1006);
    vi.advanceTimersByTime(0);

    expect(closes).toEqual([{ code: 1006, reason: "" }]);
  });

  it("refuses a code a browser refuses, and closes nothing", () => {
    const { socket, closes } = opened();
    socket.open();

    for (const code of [999, 1001, 1005, 2999, 5000]) expect(() => socket.close(code)).toThrow(expect.objectContaining({ name: "InvalidAccessError" }));
    vi.advanceTimersByTime(0);

    expect(socket.readyState).toBe(FakeSocket.OPEN);
    expect(closes).toEqual([]);
    socket.close(3000);
    vi.advanceTimersByTime(0);
    expect(closes).toEqual([{ code: 3000, reason: "" }]);
    const last = opened();
    last.socket.open();
    last.socket.close(4999);
    vi.advanceTimersByTime(0);
    expect(last.closes).toEqual([{ code: 4999, reason: "" }]);
  });
});
