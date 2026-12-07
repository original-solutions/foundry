import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router";
import { render } from "@testing-library/react";
import type { ReactNode } from "react";
import { expect, vi } from "vitest";
import { ComposerDraftsProvider } from "./composerDraft";
import { emptyState } from "./fleet";
import { FleetViewContext, type FleetViewValue } from "./FleetView";
import { buttonShape, fieldLook } from "./Modal";
import { paths, rootSearch } from "./routing";
import type { PageProps } from "./SettingsPage";

export function pageProps(over: Partial<PageProps> = {}): PageProps {
  return {
    state: { ...emptyState, synced: true },
    machines: [],
    here: undefined,
    notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
    ...over,
  };
}

export async function renderApp(ui: ReactNode, path = "/") {
  const root = createRootRoute({ validateSearch: rootSearch, component: () => <>{ui}</> });
  const router = createRouter({
    routeTree: root.addChildren(paths.map((path) => createRoute({ getParentRoute: () => root, path }))),
    history: createMemoryHistory({ initialEntries: [path] }),
  });
  await router.load();
  const client = new QueryClient({ defaultOptions: { mutations: { retry: false } } });
  const view = render(
    <QueryClientProvider client={client}>
      <ComposerDraftsProvider>
        <RouterProvider router={router} />
      </ComposerDraftsProvider>
    </QueryClientProvider>,
  );
  return { ...view, client };
}

export type Call = { url: string; method: string; body: unknown };

export function expectButtonShape(element: HTMLElement) {
  const classes = element.className.split(" ");
  expect(classes).toEqual(expect.arrayContaining(buttonShape.split(" ")));
  const borders = classes.filter((c) => /^border-(?!0|2|4)[a-z]/.test(c));
  const hovers = classes.filter((c) => c.startsWith("hover:bg-"));
  expect(borders.length, element.className).toBeLessThanOrEqual(1);
  expect(hovers.length, element.className).toBeLessThanOrEqual(1);
}

export function expectFieldLook(element: HTMLElement) {
  const classes = element.className.split(" ");
  expect(classes).toEqual(expect.arrayContaining(fieldLook.split(" ")));
  expect(classes).not.toContain("focus:outline-none");
}

export function mockFetch(...answers: Response[]): Call[] {
  const calls: Call[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      if (url === "/api/briefs") return json(200, {});
      if (url === "/api/attention") return json(200, { items: [] });
      if (url === "/api/placements") return json(200, { requests: [] });
      if (url === "/api/placements/preview") return json(200, { pick: null, room: {}, reasons: [] });
      if (url === "/api/machines") return json(200, { me: "me", machines: [] });
      if (/^\/api\/workspaces\/[^/]+\/pr$/.test(url)) return json(200, { branch: "b", pushed: false, unpushed: 0, pr: null, unreachable: false });
      calls.push({ url, method: init.method ?? "GET", body: init.body ? JSON.parse(String(init.body)) : undefined });
      const next = answers.shift();
      if (!next) throw new Error("unexpected request");
      return next;
    }),
  );
  return calls;
}

export const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

export class FakeSocket {
  static all: FakeSocket[] = [];
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;

  readyState = FakeSocket.CONNECTING;
  binaryType = "blob";
  sent: (string | Uint8Array)[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: ((event: { code: number; reason: string }) => void) | null = null;
  readonly url: string;

  constructor(url: string) {
    this.url = url;
    FakeSocket.all.push(this);
  }

  send(data: string | Uint8Array) {
    this.sent.push(data);
  }

  close(code?: number, reason = "") {
    if (code !== undefined && code !== 1000 && (code < 3000 || code > 4999)) throw new DOMException(`close code ${code} is not allowed`, "InvalidAccessError");
    if (this.readyState === FakeSocket.CLOSING || this.readyState === FakeSocket.CLOSED) return;
    const failed = this.readyState === FakeSocket.CONNECTING;
    this.readyState = FakeSocket.CLOSING;
    setTimeout(() => {
      if (this.readyState === FakeSocket.CLOSING) this.end(failed ? 1006 : (code ?? 1005), failed ? "" : reason);
    }, 0);
  }

  get live() {
    return this.readyState === FakeSocket.CONNECTING || this.readyState === FakeSocket.OPEN;
  }

  open() {
    this.readyState = FakeSocket.OPEN;
    this.onopen?.();
  }

  deliver(data: string | ArrayBuffer) {
    this.onmessage?.({ data });
  }

  end(code: number, reason = "") {
    this.readyState = FakeSocket.CLOSED;
    this.onclose?.({ code, reason });
  }

  static install() {
    FakeSocket.all = [];
    vi.stubGlobal("WebSocket", FakeSocket);
  }

  static last(): FakeSocket {
    const socket = FakeSocket.all.at(-1);
    if (!socket) throw new Error("no socket was opened");
    return socket;
  }
}

export function withFleet(ui: ReactNode, over: Partial<FleetViewValue> = {}) {
  const value: FleetViewValue = {
    sent: { ...emptyState, synced: true },
    state: { ...emptyState, synced: true },
    connected: true,
    samples: {},
    link: { tries: 0, retry: () => {} },
    memory: undefined,
    remembering: false,
    stale: false,
    briefs: {},
    here: undefined,
    machines: [],
    ...over,
  };
  return <FleetViewContext.Provider value={value}>{ui}</FleetViewContext.Provider>;
}
