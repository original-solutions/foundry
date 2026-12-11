// @vitest-environment node
/// <reference types="node" />
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { build, type Rolldown } from "vite";
import { describe, expect, it } from "vitest";

const webDir = join(import.meta.dirname, "..", "..");
const stems = readFileSync(join(webDir, "src", "fonts", "VERSIONS"), "utf8")
  .split("\n")
  .filter((line) => line.trim() !== "")
  .map((line) => line.trim().split(/\s+/)[0].replace(/\.woff2$/, ""));

describe("the web build", () => {
  it("emits the five pinned Flow fonts as woff2 assets", async () => {
    const result = await build({
      root: webDir,
      configFile: join(webDir, "vite.config.ts"),
      logLevel: "silent",
      build: { write: false },
    });
    const outputs = (Array.isArray(result) ? result : [result]) as Rolldown.RolldownOutput[];
    const fonts = outputs
      .flatMap((out) => out.output)
      .map((chunk) => chunk.fileName)
      .filter((name) => name.endsWith(".woff2"));
    expect(fonts).toHaveLength(5);
    expect(stems).toHaveLength(5);
    for (const stem of stems) {
      expect(fonts.filter((name) => name.startsWith(`assets/${stem}-`)), stem).toHaveLength(1);
    }
  }, 120_000);
});
