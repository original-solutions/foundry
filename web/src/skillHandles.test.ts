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
  const modes: string[] = [];
  let failure: "error" | "abort" | "open" | undefined;
  const opened: { name: string; store: string; key: string }[] = [];
  const created: string[] = [];
  const indexedDB = {
    open(name: string) {
      const request: Request<unknown> = {};
      queueMicrotask(() => {
        if (failure === "open") {
          request.error = new Error("storage blocked");
          request.onerror?.();
          return;
        }
        const db = {
          objectStoreNames: { contains: (store: string) => stores.has(store) },
          createObjectStore(store: string) {
            created.push(`${name}/${store}`);
            stores.set(store, new Map());
          },
          transaction(store: string, mode: string) {
            modes.push(mode);
            const tx: { oncomplete?: () => void; onerror?: () => void; onabort?: () => void; error?: Error; objectStore: (s: string) => unknown } = {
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
                  if (mode === "readonly") throw new Error("ReadOnlyError");
                  if (failure) {
                    tx.error = new Error("quota");
                    queueMicrotask(() => (failure === "abort" ? tx.onabort?.() : tx.onerror?.()));
                    return {};
                  }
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
  return { indexedDB, stores, created, opened, modes, fail: (kind: "error" | "abort" | "open") => (failure = kind) };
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

describe("skillHandles transactions", () => {
  const entry = { handle: { name: "lib" } as FileSystemDirectoryHandle, path: "" };

  it("reads in a readonly transaction and writes in a readwrite one", async () => {
    await put("a", entry);
    await get("a");
    expect(fake.modes).toEqual(["readwrite", "readonly"]);
  });

  it("rejects a put whose transaction errors", async () => {
    fake.fail("error");
    await expect(put("a", entry)).rejects.toThrow("quota");
  });

  it("rejects a put whose transaction aborts", async () => {
    fake.fail("abort");
    await expect(put("a", entry)).rejects.toThrow("quota");
  });

  it("rejects a put and a get when the database cannot be opened, rather than hanging", async () => {
    fake.fail("open");
    await expect(put("a", entry)).rejects.toThrow("storage blocked");
    await expect(get("a")).rejects.toThrow("storage blocked");
  });
});
