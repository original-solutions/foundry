import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { get, put } from "./skillHandles";

interface Request<T> {
  result?: T;
  error?: Error;
  onsuccess?: () => void;
  onerror?: () => void;
  onupgradeneeded?: () => void;
}

function fakeIndexedDB() {
  const stores = new Map<string, Map<string, unknown>>();
  const opened: { name: string; store: string; key: string }[] = [];
  const created: string[] = [];
  const indexedDB = {
    open(name: string) {
      const request: Request<unknown> = {};
      queueMicrotask(() => {
        const db = {
          objectStoreNames: { contains: (store: string) => stores.has(store) },
          createObjectStore(store: string) {
            created.push(`${name}/${store}`);
            stores.set(store, new Map());
          },
          transaction(store: string, mode: string) {
            const tx: { oncomplete?: () => void; onerror?: () => void; objectStore: (s: string) => unknown } = {
              objectStore: () => ({
                get(key: string) {
                  opened.push({ name: `${mode}`, store, key });
                  const get: Request<unknown> = {};
                  queueMicrotask(() => {
                    get.result = stores.get(store)!.get(key);
                    get.onsuccess?.();
                  });
                  return get;
                },
                put(value: unknown, key: string) {
                  stores.get(store)!.set(key, value);
                  queueMicrotask(() => tx.oncomplete?.());
                  return {};
                },
              }),
            };
            return tx;
          },
          close() {},
        };
        request.result = db;
        if (!stores.has("handles")) request.onupgradeneeded?.();
        request.onsuccess?.();
      });
      return request;
    },
  };
  return { indexedDB, stores, created, opened };
}

let fake: ReturnType<typeof fakeIndexedDB>;
beforeEach(() => {
  fake = fakeIndexedDB();
  vi.stubGlobal("indexedDB", fake.indexedDB);
});
afterEach(() => vi.unstubAllGlobals());

describe("skillHandles", () => {
  const entry = { handle: { name: "lib" } as FileSystemDirectoryHandle, path: "review" };

  it("creates the handles store in foundry-skills on first open", async () => {
    await get("review");
    expect(fake.created).toEqual(["foundry-skills/handles"]);
  });

  it("answers undefined for a name it holds no handle for", async () => {
    expect(await get("nothing")).toBeUndefined();
  });

  it("puts an entry under the name and gets it back", async () => {
    await put("review", entry);
    expect(fake.stores.get("handles")!.get("review")).toBe(entry);
    expect(await get("review")).toBe(entry);
  });

  it("replaces the entry of a name that is put again", async () => {
    await put("review", entry);
    const next = { handle: { name: "other" } as FileSystemDirectoryHandle, path: "" };
    await put("review", next);
    expect(await get("review")).toBe(next);
  });
});
