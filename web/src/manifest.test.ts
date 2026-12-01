import { describe, expect, it } from "vitest";
import index from "../index.html?raw";
import manifestText from "../public/manifest.webmanifest?raw";

const manifest = JSON.parse(manifestText) as Record<string, unknown>;
// Each icon under public/, as the data URL of its bytes.
const pngs = import.meta.glob("../public/*.png", { query: "?inline", import: "default", eager: true }) as Record<string, string>;

/** The width and height the header of PNG `path`, under public/, gives. */
function pngSize(path: string): [number, number] {
  const url = pngs[`../public/${path}`];
  expect(url, path).toBeDefined();
  const bytes = Uint8Array.from(atob(url.slice(url.indexOf(",") + 1)), (c) => c.charCodeAt(0));
  expect(String.fromCharCode(...bytes.subarray(1, 4)), path).toBe("PNG");
  const view = new DataView(bytes.buffer);
  return [view.getUint32(16), view.getUint32(20)];
}

describe("the web app manifest", () => {
  it("installs Foundry standalone at /, in the app's dark colour", () => {
    expect(manifest).toMatchObject({ name: "Foundry", short_name: "Foundry", start_url: "/", display: "standalone", background_color: "#0a0a0a", theme_color: "#0a0a0a" });
  });

  it("has the mark at 192 and 512 px, each a PNG of that size", () => {
    const icons = manifest.icons as { src: string; sizes: string; type: string }[];
    expect(icons.map((i) => [i.sizes, i.type])).toEqual([
      ["192x192", "image/png"],
      ["512x512", "image/png"],
    ]);
    for (const icon of icons) {
      const [w, h] = pngSize(icon.src.replace(/^\//, ""));
      expect(`${w}x${h}`, icon.src).toBe(icon.sizes);
    }
  });

  it("takes a share as a form posted to /share", () => {
    expect(manifest.share_target).toEqual({
      action: "/share",
      method: "POST",
      enctype: "multipart/form-data",
      params: { title: "title", text: "text", url: "url", files: [{ name: "files", accept: ["image/*", "application/pdf", "text/*", "*/*"] }] },
    });
  });

  it("is linked from the page, beside an icon for an iPhone's home screen", () => {
    expect(index).toContain('<link rel="manifest" href="/manifest.webmanifest" />');
    const touch = /<link rel="apple-touch-icon" href="\/([^"]+)" \/>/.exec(index);
    expect(touch).not.toBeNull();
    const [w, h] = pngSize(touch![1]);
    expect(w).toBe(h);
  });
});
