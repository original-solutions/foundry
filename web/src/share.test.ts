import { afterEach, describe, expect, it, vi } from "vitest";
import { readShare, taskFromShare } from "./share";
import { json } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

describe("taskFromShare", () => {
  it("puts the title, the text and the link one per line", () => {
    expect(taskFromShare({ title: "Bug", text: "The button is grey", url: "https://example.com/a" })).toBe("Bug\nThe button is grey\nhttps://example.com/a");
  });

  it("leaves out what was not shared", () => {
    expect(taskFromShare({ title: "", text: "The button is grey", url: "" })).toBe("The button is grey");
    expect(taskFromShare({ title: "", text: "", url: "https://example.com" })).toBe("https://example.com");
    expect(taskFromShare({ title: "  ", text: "\n", url: "" })).toBe("");
  });

  it("leaves out the link when the text already holds it", () => {
    expect(taskFromShare({ title: "", text: "Look at https://example.com/a please", url: "https://example.com/a" })).toBe("Look at https://example.com/a please");
    expect(taskFromShare({ title: "Page", text: "Look", url: "https://example.com/a" })).toBe("Page\nLook\nhttps://example.com/a");
  });
});

describe("readShare", () => {
  it("reads a share's task and each of its files, with its name and type", async () => {
    const fetched: string[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        fetched.push(url);
        if (url === "/api/shares/s1")
          return json(200, {
            title: "",
            text: "Fix this",
            url: "",
            files: [
              { name: "a.png", type: "image/png", size: 3 },
              { name: "b.txt", type: "text/plain", size: 2 },
            ],
          });
        if (url === "/api/shares/s1/files/0") return new Response("png", { headers: { "content-type": "image/png" } });
        if (url === "/api/shares/s1/files/1") return new Response("hi", { headers: { "content-type": "text/plain" } });
        throw new Error(`unexpected ${url}`);
      }),
    );
    const share = await readShare("s1");
    if (typeof share === "string") throw new Error(`the share was ${share}`);
    expect(share.task).toBe("Fix this");
    expect(share.files.map((f) => [f.name, f.type, f.size])).toEqual([
      ["a.png", "image/png", 3],
      ["b.txt", "text/plain", 2],
    ]);
    expect(await share.files[1].text()).toBe("hi");
    expect(fetched).toEqual(["/api/shares/s1", "/api/shares/s1/files/0", "/api/shares/s1/files/1"]);
  });

  it("is gone for a share the daemon does not keep, or one of whose files it does not", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        if (url === "/api/shares/gone") return json(404, { error: "that share is gone" });
        if (url === "/api/shares/half") return json(200, { title: "", text: "x", url: "", files: [{ name: "a.png", type: "image/png", size: 1 }] });
        return json(404, { error: "that share is gone" });
      }),
    );
    expect(await readShare("gone")).toBe("gone");
    expect(await readShare("half")).toBe("gone");
  });

  it("failed, not gone, when the daemon cannot be reached or cannot read the share", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        throw new TypeError("Failed to fetch");
      }),
    );
    expect(await readShare("s1")).toBe("failed");

    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        if (url === "/api/shares/broken") return json(500, { error: "the share could not be read" });
        if (url === "/api/shares/half") return json(200, { title: "", text: "x", url: "", files: [{ name: "a.png", type: "image/png", size: 1 }] });
        return json(500, { error: "the file could not be read" });
      }),
    );
    expect(await readShare("broken")).toBe("failed");
    expect(await readShare("half")).toBe("failed");
  });
});
